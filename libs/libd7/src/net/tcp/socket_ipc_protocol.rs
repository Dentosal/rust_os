//! Protocol between TCP sockets and netd.
//!
//! Each socket is a client of netd's [`TcpSocket`] service, with a badge of its own.
//! New sockets are created with the `Network` service.

use alloc::vec::Vec;

use d7rpc::RpcTransferFormat;

use crate::ipc::Sender;
use crate::net::NetworkError;
use d7net::{SocketAddr, tcp};

/// Requests to a TCP socket. Requests may wait for network events,
/// e.g. `Recv` until data arrives, so the method is deferred.
#[crate::ipc::service]
pub trait TcpSocket {
    #[deferred]
    fn request(request: Request) -> Result<Reply, Error>;
}

#[derive(Debug, RpcTransferFormat)]
pub struct Bind(pub SocketAddr);

#[derive(Debug, RpcTransferFormat)]
#[must_use]
pub enum BindError {
    /// Caller-requested address already in use
    AlreadyInUse,
    /// Caller-requested address was not acceptable,
    /// e.g. binding to non-available IP
    NotAcceptable,
    /// Caller requested automatically assigned port,
    /// but no ports are available for that
    NoPortsAvailable,
    /// Caller cannot bind to this address
    PermissionDenied,
}

#[derive(Debug, Clone, RpcTransferFormat)]
pub enum Request {
    GetState,
    GetOption(OptionKey),
    SetOption(Option),
    Connect {
        to: SocketAddr,
    },
    Listen,
    Accept,
    Shutdown,
    Close,
    Abort,
    Recv(u64),
    Send(Vec<u8>),
    /// A special request used to indicate that this socket is
    /// no longer used, sent by the Drop impl. Must be replied
    /// with a success reply.
    Remove,
}

/// Not `Clone`/`Eq`, as `Accept` holds a capability
#[derive(Debug, RpcTransferFormat)]
pub enum Reply {
    State(ConnectionState),
    Option(Option),
    Recv(Vec<u8>),
    /// The accepted connection, as a sender to its socket
    Accept {
        addr: SocketAddr,
        socket: Sender,
    },
    NoData,
}

impl From<()> for Reply {
    fn from(_: ()) -> Self {
        Self::NoData
    }
}

#[derive(Debug, Clone, PartialEq, Eq, RpcTransferFormat)]
pub enum Error {
    Network(NetworkError),
    Tcp(TcpError),
}
impl From<tcp::state::Error> for Error {
    fn from(error: tcp::state::Error) -> Self {
        Self::Tcp(error.into())
    }
}
impl From<NetworkError> for Error {
    fn from(error: NetworkError) -> Self {
        Self::Network(error)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, RpcTransferFormat)]
pub enum OptionKey {
    NagleDelay,
}

#[derive(Debug, Clone, PartialEq, Eq, RpcTransferFormat)]
pub enum Option {
    NagleDelay(core::time::Duration),
}

// Mirrors of `tcpstate` types: those are foreign, so they can't implement
// `RpcTransferFormat` here.

/// [`tcp::state::Error`] without the suspension variants:
/// those aren't errors, and netd never sends them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, RpcTransferFormat)]
pub enum TcpError {
    InvalidStateTransition,
    NotConnected,
    ConnectionReset,
    OutputClosed,
    ConnectionClosing,
    ListenClosed,
    TimedOut,
    /// This socket is closed, and the operation is not accepted
    Closed,
    /// This socket is listening, and the operation is not accepted
    Listening,
    EventNotActive,
    /// `RetryAfter` or `ContinueAfter` was reported as an error. A netd bug.
    Suspended,
}
impl From<tcp::state::Error> for TcpError {
    fn from(error: tcp::state::Error) -> Self {
        use tcp::state::Error as E;
        match error {
            E::InvalidStateTransition => Self::InvalidStateTransition,
            E::NotConnected => Self::NotConnected,
            E::ConnectionReset => Self::ConnectionReset,
            E::OutputClosed => Self::OutputClosed,
            E::ConnectionClosing => Self::ConnectionClosing,
            E::ListenClosed => Self::ListenClosed,
            E::TimedOut => Self::TimedOut,
            E::Closed => Self::Closed,
            E::Listening => Self::Listening,
            E::EventNotActive => Self::EventNotActive,
            E::RetryAfter(_) | E::ContinueAfter(_) => Self::Suspended,
        }
    }
}

/// `tcpstate::ChannelState`
#[derive(Debug, Clone, Copy, PartialEq, Eq, RpcTransferFormat)]
pub enum ChannelState {
    Open,
    Fin,
    Closed,
}
impl ChannelState {
    /// `tcpstate` doesn't export its `ChannelState`, so it can't be named
    /// or matched on here; its `Debug` output is the variant name.
    /// TODO: export `ChannelState` from `tcpstate`, and match on it
    fn from_tcpstate(state: impl core::fmt::Debug) -> Self {
        match alloc::format!("{:?}", state).as_str() {
            "Open" => Self::Open,
            "Fin" => Self::Fin,
            "Closed" => Self::Closed,
            other => panic!("Unknown tcpstate ChannelState {}", other),
        }
    }
}

/// [`tcp::state::ConnectionState`].
/// Only converts from it, as `tcpstate::ChannelState` can't be named here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, RpcTransferFormat)]
pub enum ConnectionState {
    Listen,
    SynSent,
    SynReceived,
    Established {
        tx_state: ChannelState,
        rx_state: ChannelState,
        close_called: bool,
        close_active: bool,
    },
    TimeWait,
    Reset,
    Closed,
}
impl From<tcp::state::ConnectionState> for ConnectionState {
    fn from(state: tcp::state::ConnectionState) -> Self {
        use tcp::state::ConnectionState as S;
        match state {
            S::Listen => Self::Listen,
            S::SynSent => Self::SynSent,
            S::SynReceived => Self::SynReceived,
            S::Established {
                tx_state,
                rx_state,
                close_called,
                close_active,
            } => Self::Established {
                tx_state: ChannelState::from_tcpstate(tx_state),
                rx_state: ChannelState::from_tcpstate(rx_state),
                close_called,
                close_active,
            },
            S::TimeWait => Self::TimeWait,
            S::Reset => Self::Reset,
            S::Closed => Self::Closed,
        }
    }
}
