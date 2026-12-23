use std::sync::Arc;

/// Metrics collector. All metric names are prefixed with `voip_` by callers.
#[derive(Clone)]
pub struct Metrics {
    registry: Arc<prometheus::Registry>,
}

impl Metrics {
    /// Create a collector that already exposes the process metrics
    /// (`voip_process_resident_memory_bytes`, CPU, open file descriptors…).
    #[allow(clippy::expect_used)] // the registry is empty
    pub fn new() -> Self {
        let registry = prometheus::Registry::new();
        #[cfg(target_os = "linux")]
        registry
            .register(Box::new(
                prometheus::process_collector::ProcessCollector::new(
                    std::process::id() as i32,
                    "voip",
                ),
            ))
            .expect("process metrics are registered once");
        Self {
            registry: Arc::new(registry),
        }
    }

    /// Register a counter
    pub fn register_counter(&self, name: &str, help: &str) -> prometheus::Counter {
        self.register(prometheus::Counter::new(name, help))
    }

    /// Register a counter with labels
    pub fn register_counter_vec(
        &self,
        name: &str,
        help: &str,
        labels: &[&str],
    ) -> prometheus::CounterVec {
        self.register(prometheus::CounterVec::new(
            prometheus::Opts::new(name, help),
            labels,
        ))
    }

    /// Register a gauge
    pub fn register_gauge(&self, name: &str, help: &str) -> prometheus::Gauge {
        self.register(prometheus::Gauge::new(name, help))
    }

    /// Register a histogram with explicit buckets
    pub fn register_histogram_with_buckets(
        &self,
        name: &str,
        help: &str,
        buckets: &[f64],
    ) -> prometheus::Histogram {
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
    ) -> prometheus::HistogramVec {
        self.register(prometheus::HistogramVec::new(
            prometheus::HistogramOpts::new(name, help),
            labels,
        ))
    }

    /// Names and labels are constants of the code: a failure here is a
    /// programming error, found the first time the service starts.
    #[allow(clippy::expect_used)]
    fn register<C>(&self, collector: prometheus::Result<C>) -> C
    where
        C: prometheus::core::Collector + Clone + 'static,
    {
        let collector = collector.expect("metric definition is valid");
        self.registry
            .register(Box::new(collector.clone()))
            .expect("metric is registered once");
        collector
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

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_metrics_are_exported() {
        let metrics = Metrics::new();
        metrics.register_counter("test_counter", "Test").inc();
        assert!(metrics.export().contains("test_counter 1"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn process_memory_is_exported() {
        assert!(Metrics::new()
            .export()
            .contains("voip_process_resident_memory_bytes"));
    }
}
