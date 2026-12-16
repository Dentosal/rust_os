use crate::ipc::Sender;

#[crate::ipc::service]
pub trait ServiceDirectory {
    fn lookup(name: &str) -> Option<Sender>;
}
