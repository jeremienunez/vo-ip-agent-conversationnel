use std::net::{Ipv4Addr, SocketAddr};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tempfile::NamedTempFile;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};

use crate::soon;

/// One of our programs, on its own as in production.
pub struct Program {
    child: Child,
    admin: SocketAddr,
    /// What it says, when it is kept.
    logs: Option<NamedTempFile>,
}

/// Free TCP address, for a program about to start.
pub async fn free_address() -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    listener.local_addr().unwrap()
}

/// Command that gets none of the environment variables of the tests, except
/// where to write what `cargo llvm-cov` measures.
pub fn isolated(path: &str) -> Command {
    const COVERAGE: &str = "LLVM_PROFILE_FILE";
    let mut command = Command::new(path);
    command.env_clear();
    if let Some(file) = std::env::var_os(COVERAGE) {
        command.env(COVERAGE, file);
    }
    command
}

impl Program {
    /// Start the program at `path` with these environment variables and no
    /// other, and wait until it answers on `admin`. Like on most systems, it
    /// is given 1024 open files, and may ask for more.
    pub async fn start(path: &str, variables: &[(&str, &str)], admin: SocketAddr) -> Self {
        Self::launch(path, variables, admin, None).await
    }

    /// Same as [`Self::start`], and keep everything the program says.
    pub async fn start_with_logs(
        path: &str,
        variables: &[(&str, &str)],
        admin: SocketAddr,
    ) -> Self {
        let logs = NamedTempFile::new().unwrap();
        Self::launch(path, variables, admin, Some(logs)).await
    }

    async fn launch(
        path: &str,
        variables: &[(&str, &str)],
        admin: SocketAddr,
        logs: Option<NamedTempFile>,
    ) -> Self {
        let output = || match &logs {
            Some(logs) => {
                let file = std::fs::OpenOptions::new().append(true).open(logs.path());
                Stdio::from(file.unwrap())
            }
            None => Stdio::inherit(),
        };
        let child = isolated("/bin/sh")
            .args(["-c", "ulimit -S -n 1024 && exec \"$0\"", path])
            .envs(variables.iter().copied())
            .stdout(output())
            .stderr(output())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let program = Self { child, admin, logs };
        soon("start of the program", async {
            while TcpStream::connect(admin).await.is_err() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        program
    }

    /// Answer to `GET path`, headers included.
    pub async fn get(&self, path: &str) -> String {
        let mut stream = TcpStream::connect(self.admin).await.unwrap();
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        answer
    }

    /// Stop the program, and return everything it said.
    pub async fn stop_and_read_logs(mut self) -> String {
        let logs = self.logs.take().expect("the logs were not kept");
        assert!(self.stop().await.success());
        std::fs::read_to_string(logs.path()).unwrap()
    }

    /// Ask the program to stop, as Docker, systemd and Kubernetes do.
    pub async fn stop(mut self) -> ExitStatus {
        let id = self.child.id().unwrap().to_string();
        let kill = Command::new("kill").args(["-TERM", &id]).status().await;
        assert!(kill.unwrap().success());
        soon("stop of the program", self.child.wait())
            .await
            .unwrap()
    }
}
