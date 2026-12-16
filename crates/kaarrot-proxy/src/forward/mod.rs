pub mod fcgi;
pub mod http;
pub mod proxy;
pub mod script_file;
pub mod static_file;
pub mod upgrade;

pub type BoxBody = http_body_util::combinators::BoxBody<bytes::Bytes, std::io::Error>;

pub fn empty_body() -> BoxBody {
    use http_body_util::BodyExt;
    http_body_util::Empty::<bytes::Bytes>::new()
        .map_err(|never| match never {})
        .boxed()
}

pub fn bytes_body(bytes: &'static [u8]) -> BoxBody {
    use http_body_util::BodyExt;
    http_body_util::Full::new(bytes::Bytes::from_static(bytes))
        .map_err(|never| match never {})
        .boxed()
}

pub fn owned_bytes_body(bytes: Vec<u8>) -> BoxBody {
    use http_body_util::BodyExt;
    http_body_util::Full::new(bytes::Bytes::from(bytes))
        .map_err(|never| match never {})
        .boxed()
}
