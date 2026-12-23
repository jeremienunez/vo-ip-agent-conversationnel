//! Event bus tests against a real NATS server.
//!
//! ```sh
//! TEST_NATS_URL=nats://user:password@127.0.0.1:4222 \
//!     cargo test -p voip-common -- --include-ignored
//! ```

use std::time::Duration;

use futures_util::StreamExt;
use prost::Message;

use voip_common::proto::common::{Event, EventType};
use voip_common::EventBus;

fn url() -> String {
    std::env::var("TEST_NATS_URL").expect("TEST_NATS_URL is not set")
}

#[tokio::test]
#[ignore = "needs TEST_NATS_URL"]
async fn published_events_reach_the_subscribers() {
    let bus = EventBus::connect(&url()).await.unwrap();
    assert!(bus.is_connected());
    let subject = format!("test.{}", uuid::Uuid::new_v4().simple());
    let mut subscriber = bus.subscribe(&subject).await.unwrap();
    bus.ping().await.unwrap();

    let event = Event {
        id: "42".into(),
        r#type: EventType::CallEnded.into(),
        ..Default::default()
    };
    bus.publish_proto(&subject, event.clone()).await.unwrap();

    let message = tokio::time::timeout(Duration::from_secs(5), subscriber.next())
        .await
        .expect("the event did not arrive")
        .unwrap();
    assert_eq!(Event::decode(message.payload).unwrap(), event);
}

#[tokio::test]
#[ignore = "needs TEST_NATS_URL"]
async fn requests_and_replies_travel_as_json() {
    let bus = EventBus::connect(&url()).await.unwrap();
    let subject = format!("test.{}", uuid::Uuid::new_v4().simple());
    let mut requests = bus.responder(&subject).await.unwrap();
    bus.ping().await.unwrap();

    let answering = bus.clone();
    tokio::spawn(async move {
        let request = requests.next().await.unwrap();
        let question: Vec<u32> = serde_json::from_slice(&request.payload).unwrap();
        let reply_to = request.reply.unwrap();
        let sum: u32 = question.iter().sum();
        answering.publish(&reply_to, &sum).await.unwrap();
    });

    let answer: u32 = tokio::time::timeout(
        Duration::from_secs(5),
        bus.request(&subject, &vec![20_u32, 22]),
    )
    .await
    .expect("no answer")
    .unwrap();
    assert_eq!(answer, 42);
}

#[tokio::test]
#[ignore = "needs TEST_NATS_URL"]
async fn wrong_credentials_are_refused_without_leaking_them() {
    let mut url: async_nats::ServerAddr = url().parse().unwrap();
    if url.username().is_none() {
        // The server of the test accepts everyone.
        return;
    }
    url = format!("nats://voip:wrong-password@{}:{}", url.host(), url.port())
        .parse()
        .unwrap();
    let url = format!("nats://voip:wrong-password@{}:{}", url.host(), url.port());
    let error = EventBus::connect(&url)
        .await
        .err()
        .expect("must be refused");
    assert!(!error.to_string().contains("wrong-password"), "{error}");
}
