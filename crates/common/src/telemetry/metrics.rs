use std::sync::Arc;

use crate::Result;

/// Metrics collector. All metric names are prefixed with `voip_` by callers.
#[derive(Clone)]
pub struct Metrics {
    registry: Arc<prometheus::Registry>,
}

impl Metrics {
    /// Create a collector that already exposes the process metrics
    /// (`voip_process_resident_memory_bytes`, CPU, open file descriptors…).
    pub fn new() -> Result<Self> {
        let registry = prometheus::Registry::new();
        #[cfg(target_os = "linux")]
        registry.register(Box::new(
            prometheus::process_collector::ProcessCollector::new(std::process::id() as i32, "voip"),
        ))?;
        Ok(Self {
            registry: Arc::new(registry),
        })
    }

    /// Register a counter
    pub fn register_counter(&self, name: &str, help: &str) -> Result<prometheus::Counter> {
        self.register(prometheus::Counter::new(name, help))
    }

    /// Register a counter with labels
    pub fn register_counter_vec(
        &self,
        name: &str,
        help: &str,
        labels: &[&str],
    ) -> Result<prometheus::CounterVec> {
        self.register(prometheus::CounterVec::new(
            prometheus::Opts::new(name, help),
            labels,
        ))
    }

    /// Register a gauge
    pub fn register_gauge(&self, name: &str, help: &str) -> Result<prometheus::Gauge> {
        self.register(prometheus::Gauge::new(name, help))
    }

    /// Register a histogram with explicit buckets
    pub fn register_histogram_with_buckets(
        &self,
        name: &str,
        help: &str,
        buckets: &[f64],
    ) -> Result<prometheus::Histogram> {
        self.register(prometheus::Histogram::with_opts(
            prometheus::HistogramOpts::new(name, help).buckets(buckets.to_vec()),
        ))
    }

    /// Register a histogram with labels
    pub fn register_histogram_vec(
        &self,
        name: &str,
        help: &str,
        labels: &[&str],
    ) -> Result<prometheus::HistogramVec> {
        self.register(prometheus::HistogramVec::new(
            prometheus::HistogramOpts::new(name, help),
            labels,
        ))
    }

    /// Names and labels are constants of the code: a failure here is a
    /// programming error, found the first time the service starts.
    fn register<C>(&self, collector: prometheus::Result<C>) -> Result<C>
    where
        C: prometheus::core::Collector + Clone + 'static,
    {
        let collector = collector?;
        self.registry.register(Box::new(collector.clone()))?;
        Ok(collector)
    }

    /// Export metrics in the Prometheus text format
    pub fn export(&self) -> String {
        prometheus::TextEncoder::new()
            .encode_to_string(&self.registry.gather())
            .unwrap_or_else(|error| {
                tracing::error!(%error, "metrics could not be encoded");
                String::new()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_metrics_are_exported() {
        let metrics = Metrics::new().unwrap();
        let counter = metrics.register_counter("test_counter", "Test").unwrap();
        counter.inc();
        assert!(metrics.export().contains("test_counter 1"));
    }

    #[test]
    fn a_name_is_only_used_once_and_must_be_valid() {
        let metrics = Metrics::new().unwrap();
        assert!(metrics.register_gauge("phones", "Test").is_ok());
        assert!(metrics.register_gauge("phones", "Test").is_err());
        assert!(metrics.register_gauge("not a name", "Test").is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn process_memory_is_exported() {
        assert!(Metrics::new()
            .unwrap()
            .export()
            .contains("voip_process_resident_memory_bytes"));
    }
}
