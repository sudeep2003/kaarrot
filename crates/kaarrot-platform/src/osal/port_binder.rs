use std::net::TcpListener;

use crate::osal::PlatformError;

#[derive(Debug)]
pub struct BoundPort {
    pub listener: TcpListener,
}

impl BoundPort {
    pub fn port(&self) -> std::io::Result<u16> {
        Ok(self.listener.local_addr()?.port())
    }
}

#[derive(Debug)]
pub struct PortPair {
    pub http: BoundPort,
    pub https: BoundPort,
}

pub trait PortBinder {
    fn bind(&self, port: u16) -> Result<BoundPort, PlatformError>;

    fn bind_pair(
        &self,
        lan: bool,
        desired: (u16, u16),
        fallback: (u16, u16),
    ) -> Result<PortPair, PlatformError>;
}
