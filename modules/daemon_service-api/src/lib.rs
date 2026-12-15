#![no_std]
#![deny(unused_must_use)]

#[macro_use]
extern crate alloc;

trait Service {
    fn register() {}
}

// let register = ipc::ReliableSubscription::<Registration>::exact("serviced/register").unwrap();
