pub trait SystemMetrics {
    fn rss_bytes(&self, pid: u32) -> Option<u64>;

    fn load_average(&self) -> Option<[f64; 3]>;
}
