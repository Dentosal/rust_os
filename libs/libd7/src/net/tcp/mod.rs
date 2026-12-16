use d7net::{Ipv4Addr, SocketAddr};

use crate::{
    ipc::{CallError, RpcError},
    net::{NetworkError, ToSocketAddrs, with_netd},
    syscall::SyscallErrorCode,
};

pub mod socket_ipc_protocol;

use self::socket_ipc_protocol as proto;
use self::socket_ipc_protocol::TcpSocketClient;

#[derive(Debug)]
pub enum Error {
    Bind(proto::BindError),
    Protocol(proto::Error),
    Syscall(SyscallErrorCode),
    /// Calling netd failed
    Rpc(RpcError),
}
impl<R> From<CallError<R>> for Error {
    fn from(e: CallError<R>) -> Error {
        Self::Rpc(e.into())
    }
}
impl From<proto::BindError> for Error {
    fn from(e: proto::BindError) -> Error {
        Self::Bind(e)
    }
}
impl From<proto::Error> for Error {
    fn from(e: proto::Error) -> Error {
        Self::Protocol(e)
    }
}
impl From<NetworkError> for Error {
    fn from(e: NetworkError) -> Error {
        Self::Protocol(e.into())
    }
}
impl From<SyscallErrorCode> for Error {
    fn from(e: SyscallErrorCode) -> Error {
        Self::Syscall(e)
    }
}

/// A TCP socket in netd
struct SocketInner {
    client: TcpSocketClient,
}
impl SocketInner {
    fn new(bind: SocketAddr) -> Result<Self, Error> {
        // Reaching netd, calling it, and binding
        let tx = with_netd(|netd| netd.new_socket_tcp(proto::Bind(bind)))???;
        Self::connect(tx)
    }

    /// Socket from its sender, e.g. an accepted connection
    fn connect(tx: crate::ipc::Sender) -> Result<Self, Error> {
        Ok(Self {
            client: TcpSocketClient::connect(tx)?,
        })
    }

    fn request(&self, request: proto::Request) -> Result<proto::Reply, Error> {
        Ok(self.client.request(request)??)
    }
}

impl Drop for SocketInner {
    fn drop(&mut self) {
        log::debug!("Dropping TCP socket");
        let r = self.request(proto::Request::Remove);
        if let Err(e) = r {
            log::warn!("Dropping TCP socket failed: {:?}", e);
        }
    }
}

/// A TCP connection
pub struct Stream {
    inner: SocketInner,
}
impl Stream {
    /// Connect to a given host and port.
    /// Use `port = 0` to auto-assign a free port.
    pub fn connect<A: ToSocketAddrs>(addr: A) -> Result<Self, Error> {
        // Resolved first, so that a failure doesn't create a socket
        let to = addr
            .to_socket_addrs()?
            .next()
            .ok_or(NetworkError::InvalidSocketAddr)?;
        let inner = SocketInner::new(SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), 0))?;
        let r = inner.request(proto::Request::Connect { to })?;
        assert!(matches!(r, proto::Reply::NoData), "Invalid reply variant");
        Ok(Self { inner })
    }

    pub fn state(&self) -> Result<proto::ConnectionState, Error> {
        let r = self.inner.request(proto::Request::GetState)?;
        let proto::Reply::State(state) = r else {
            unreachable!("Invalid reply variant");
        };
        Ok(state)
    }

    /// Close outgoing data stream
    pub fn shutdown(&self) -> Result<(), Error> {
        let r = self.inner.request(proto::Request::Shutdown)?;
        assert!(matches!(r, proto::Reply::NoData), "Invalid reply variant");
        Ok(())
    }

    pub fn close(&self) -> Result<(), Error> {
        let r = self.inner.request(proto::Request::Close)?;
        assert!(matches!(r, proto::Reply::NoData), "Invalid reply variant");
        Ok(())
    }

    pub fn abort(&self) -> Result<(), Error> {
        let r = self.inner.request(proto::Request::Abort)?;
        assert!(matches!(r, proto::Reply::NoData), "Invalid reply variant");
        Ok(())
    }

    pub fn send(&self, data: &[u8]) -> Result<(), Error> {
        let r = self.inner.request(proto::Request::Send(data.to_vec()))?;
        assert!(matches!(r, proto::Reply::NoData), "Invalid reply variant");
        Ok(())
    }

    pub fn recv(&self, buffer: &mut [u8]) -> Result<usize, Error> {
        let r = self
            .inner
            .request(proto::Request::Recv(buffer.len() as u64))?;
        let proto::Reply::Recv(data) = r else {
            unreachable!("Invalid reply variant");
        };
        buffer[..data.len()].copy_from_slice(&data);
        Ok(data.len())
    }
}

/// A TCP connection
pub struct Listener {
    inner: SocketInner,
}
impl Listener {
    /// Bind to given host and port.
    /// Use `port = 0` to auto-assign a free port.
    pub fn bind(addr: SocketAddr) -> Result<Self, Error> {
        let inner = SocketInner::new(addr)?;
        let r = inner.request(proto::Request::Listen)?;
        assert!(matches!(r, proto::Reply::NoData), "Invalid reply variant");
        Ok(Self { inner })
    }

    /// Accept a new incoming connection.
    ///
    /// This function will block the calling thread until a new TCP connection is established.
    /// When established, the corresponding Stream and the remote peer's address will be returned.
    pub fn accept(&self) -> Result<(Stream, SocketAddr), Error> {
        let r = self.inner.request(proto::Request::Accept)?;
        match r {
            proto::Reply::Accept { addr, socket } => Ok((
                Stream {
                    inner: SocketInner::connect(socket)?,
                },
                addr,
            )),
            _ => panic!("Invalid reply variant"),
        }
    }

    pub fn state(&self) -> Result<proto::ConnectionState, Error> {
        let r = self.inner.request(proto::Request::GetState)?;
        let proto::Reply::State(state) = r else {
            unreachable!("Invalid reply variant");
        };
        Ok(state)
    }

    pub fn close(&self) -> Result<(), Error> {
        let r = self.inner.request(proto::Request::Close)?;
        assert!(matches!(r, proto::Reply::NoData), "Invalid reply variant");
        Ok(())
    }
}
