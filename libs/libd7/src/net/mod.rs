#![allow(unreachable_code)] // TODO remove this

use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

pub use d7net;

pub mod tcp;
// pub mod udp;

pub use d7net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use crate::ipc::protocols::NetworkClient;
use d7net::dns;

/// Used to acknowledge a reliable message
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
pub struct SocketId(u64);
impl SocketId {
    pub fn from_u64(v: u64) -> Self {
        Self(v)
    }

    pub fn as_u64(self) -> u64 {
        self.0
    }
}

/// Possible errors when sending to or receiving from network
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Deserialize,
    Serialize,
    d7rpc::RpcTransferFormat,
)]
pub enum NetworkError {
    /// No suitable interfaces available
    NoInterfaces,
    /// No routers available
    NoRouters,
    /// A required ARP entry is misising
    NoArpEntry,
    /// No IP address configured for the interface
    NoIpAddr,
    /// Error occurred during name resolution (usually DNS error)
    NameResolution,
    /// Socket address was not valid, or did not resolve to any address
    InvalidSocketAddr,
    /// netd couldn't be reached
    ServiceUnavailable,
}

/// netd's `Network` service, connected on first use.
/// Behind a lock, as a client can only have one call in flight.
static NETD: spin::Mutex<Option<NetworkClient>> = spin::Mutex::new(None);

/// Call netd's `Network` service.
/// The lock is held for the call, so `f` must not call this again.
pub(crate) fn with_netd<R>(f: impl FnOnce(&NetworkClient) -> R) -> Result<R, NetworkError> {
    let mut netd = NETD.lock();
    if netd.is_none() {
        *netd = Some(connect_netd()?);
    }
    Ok(f(netd.as_ref().expect("Connected above")))
}

#[cfg(not(feature = "custom-bootstrap-channel"))]
fn connect_netd() -> Result<NetworkClient, NetworkError> {
    let srv_dir = crate::bootstrap::srv_dir().ok_or(NetworkError::ServiceUnavailable)?;
    // Waits until netd has registered it
    let tx = match srv_dir.lookup("netd/network") {
        Ok(Some(tx)) => tx,
        Ok(None) => return Err(NetworkError::ServiceUnavailable),
        Err(err) => {
            log::warn!("netd lookup failed: {:?}", err);
            return Err(NetworkError::ServiceUnavailable);
        },
    };
    NetworkClient::connect_public(&tx).map_err(|err| {
        log::warn!("Connecting to netd failed: {:?}", err);
        NetworkError::ServiceUnavailable
    })
}

/// Processes with a custom bootstrap channel have no service directory
#[cfg(feature = "custom-bootstrap-channel")]
fn connect_netd() -> Result<NetworkClient, NetworkError> {
    Err(NetworkError::ServiceUnavailable)
}

pub trait ToSocketAddrs {
    type Iter: Iterator<Item = SocketAddr>;
    fn to_socket_addrs(&self) -> Result<Self::Iter, NetworkError>;
}

impl ToSocketAddrs for SocketAddr {
    type Iter = impl Iterator<Item = SocketAddr>;
    fn to_socket_addrs(&self) -> Result<Self::Iter, NetworkError> {
        Ok(core::iter::once(*self))
    }
}

impl ToSocketAddrs for (IpAddr, u16) {
    type Iter = impl Iterator<Item = SocketAddr>;
    fn to_socket_addrs(&self) -> Result<Self::Iter, NetworkError> {
        Ok(core::iter::once(SocketAddr::new(self.0, self.1)))
    }
}

impl ToSocketAddrs for (Ipv4Addr, u16) {
    type Iter = impl Iterator<Item = SocketAddr>;
    fn to_socket_addrs(&self) -> Result<Self::Iter, NetworkError> {
        Ok(core::iter::once(SocketAddr::new(
            IpAddr::V4(self.0),
            self.1,
        )))
    }
}

impl ToSocketAddrs for (Ipv6Addr, u16) {
    type Iter = impl Iterator<Item = SocketAddr>;
    fn to_socket_addrs(&self) -> Result<Self::Iter, NetworkError> {
        Ok(core::iter::once(SocketAddr::new(
            IpAddr::V6(self.0),
            self.1,
        )))
    }
}

impl ToSocketAddrs for (&str, u16) {
    type Iter = impl Iterator<Item = SocketAddr>;

    #[auto_enums::auto_enum(Transpose, Iterator)]
    fn to_socket_addrs(&self) -> Result<Self::Iter, NetworkError> {
        let host: &str = self.0;
        let port: u16 = self.1;

        if let Ok(addr) = host.parse::<IpAddr>() {
            Ok(core::iter::once(SocketAddr::new(addr, port)))
        } else {
            // Resolve address
            // TODO: ipv6 support
            let r: Result<Vec<dns::QueryResult>, dns::NxDomain> =
                match with_netd(|netd| netd.dns_resolve(host, dns::QueryType::A))? {
                    Ok(r) => r,
                    Err(err) => {
                        log::warn!("DNS request failed: {:?}", err);
                        return Err(NetworkError::NameResolution);
                    },
                };

            #[nested]
            match r {
                Ok(v) => Ok(v.into_iter().map(move |a| match a {
                    dns::QueryResult::A(addr) => SocketAddr::new(IpAddr::V4(addr), port),
                    _ => unreachable!("Mismatching DNS record returned"),
                })),
                Err(_) => Ok(core::iter::empty()),
            }
        }
        .transpose_ok()
    }
}

impl ToSocketAddrs for &str {
    type Iter = impl Iterator<Item = SocketAddr>;
    fn to_socket_addrs(&self) -> Result<Self::Iter, NetworkError> {
        let mut it = self.rsplit(":");
        let port = it
            .next()
            .and_then(|v| v.parse::<u16>().ok())
            .ok_or(NetworkError::InvalidSocketAddr)?;

        let host_str = it.next().ok_or(NetworkError::InvalidSocketAddr)?;

        if it.next().is_some() {
            return Err(NetworkError::InvalidSocketAddr);
        }

        // Accept form [::1]:80 and even [127.0.0.1]:80 had [example.org]:80
        let host_str = host_str
            .strip_prefix("[")
            .and_then(|s| s.strip_suffix("]"))
            .unwrap_or(host_str);

        (host_str, port).to_socket_addrs()
    }
}
