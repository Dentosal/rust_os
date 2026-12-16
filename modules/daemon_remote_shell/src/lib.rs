#![no_std]
#![deny(unused_must_use)]
#![allow(clippy::field_reassign_with_default)]

#[macro_use]
extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;

#[macro_use]
extern crate libd7;

use d7_daemon_service_api::{ROUTING_LOOKUP, RoutingClient};
use libd7::{
    bootstrap::{self, BootstrapSend},
    fs, ipc,
    net::{Ipv4Addr, SocketAddr, tcp},
    syscall,
};

/// Started commands, for service directories of their own
struct Jobs {
    routing: RoutingClient,
    next_id: u64,
}
impl Jobs {
    fn new() -> Self {
        let routing = bootstrap::srv_dir()
            .expect("No service directory")
            .lookup(ROUTING_LOOKUP)
            .expect("call to lookup failed")
            .expect("Routing sender not available");
        Self {
            routing: RoutingClient::connect(routing).expect("Connecting to routing failed"),
            next_id: 0,
        }
    }

    /// A service directory for a new job, e.g. "rshd/job_0"
    fn new_srv_dir(&mut self) -> Result<ipc::Sender, String> {
        let name = format!("job_{}", self.next_id);
        self.next_id += 1;
        match self.routing.child(&name) {
            Ok(Ok(tx)) => Ok(tx),
            Ok(Err(err)) => Err(format!("{:?}", err)),
            Err(err) => Err(format!("{:?}", err)),
        }
    }
}

#[unsafe(no_mangle)]
fn main() -> u64 {
    // netd is waited for on the first call to it
    if let Err(err) = main_inner() {
        println!("Error: {:?}", err);
        return 1;
    }

    0
}

fn main_inner() -> Result<(), tcp::Error> {
    println!("Listen");
    let socket = tcp::Listener::bind(SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), 80))?;
    let mut jobs = Jobs::new();

    while let Ok((client, addr)) = socket.accept() {
        // TODO: move this to another thread if we ever support those

        println!("New connection from {}", addr);
        if let Err(err) = session(&client, &mut jobs) {
            println!("Client {} error: {:?}", addr, err);
        }
        println!("Connection from {} closed", addr);
    }

    Ok(())
}

/// Remote shell session
fn session(client: &tcp::Stream, jobs: &mut Jobs) -> Result<(), tcp::Error> {
    let mut pending: Vec<u8> = Vec::new();
    let mut buffer = [0; 1024];

    loop {
        let n = client.recv(&mut buffer)?;
        if n == 0 {
            // Peer closed its end; ignore the rest
            client.close()?;
            return Ok(());
        }

        pending.extend_from_slice(&buffer[..n]);

        // Run every complete line, keep the incomplete tail buffered
        while let Some(nl) = pending.iter().position(|&b| b == b'\n') {
            let rest = pending.split_off(nl + 1);
            let line = core::mem::replace(&mut pending, rest);
            match run_command(&line, jobs, |s| client.send(s.as_bytes()))? {
                AfterCommand::Continue => {},
                AfterCommand::Exit => {
                    client.close()?;
                    return Ok(());
                },
            }
        }
    }
}

enum AfterCommand {
    Continue,
    Exit,
}

/// Returns error iff the closure fails, other errors reported in text through it
fn run_command<F: Fn(String) -> Result<(), E>, E>(
    cmd: &[u8], jobs: &mut Jobs, f: F,
) -> Result<AfterCommand, E> {
    let Ok(cmd) = core::str::from_utf8(cmd) else {
        f("Invalid UTF-8\n".into())?;
        return Ok(AfterCommand::Continue);
    };

    let Some(cmd) = shlex::split(cmd) else {
        f("Invalid command\n".into())?;
        return Ok(AfterCommand::Continue);
    };

    if cmd.is_empty() {
        return Ok(AfterCommand::Continue);
    }

    let mut it = cmd.into_iter();
    let cmd = it.next().unwrap();
    let args: Vec<String> = it.collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    // TODO: more built in commands, esp. job control and scripting
    if cmd.as_str() == "exit" {
        return Ok(AfterCommand::Exit);
    }

    match fs::read(&format!("/bin/{}", cmd)) {
        Ok(image) => {
            let srv_dir = match jobs.new_srv_dir() {
                Ok(tx) => tx,
                Err(err) => {
                    f(format!("Command failed to start: {}: {}\n", cmd, err))?;
                    return Ok(AfterCommand::Continue);
                },
            };

            let (process, bootstrap_tx) = match syscall::exec(&image, &args) {
                Ok(v) => v,
                Err(err) => {
                    // TODO: case-by-case messages?
                    f(format!("Command failed to start: {}: {:?}\n", cmd, err))?;
                    return Ok(AfterCommand::Continue);
                },
            };

            let mut bootstrap_data = BootstrapSend::default();
            bootstrap_data.srv_dir = Some(ipc::Transfer::Move(srv_dir));
            if let Err(err) = bootstrap_data.send(&bootstrap_tx) {
                f(format!("Command failed to start: {}: {:?}\n", cmd, err))?;
                return Ok(AfterCommand::Continue);
            }

            // TODO: IO redirect, and waiting for completion
            f(format!("Started {} as {}\n", cmd, process.pid().as_u64()))?;
            Ok(AfterCommand::Continue)
        },
        Err(err) => {
            // TODO: case-by-case messages
            f(format!("Command not found: {}: {:?}\n", cmd, err))?;
            Ok(AfterCommand::Continue)
        },
    }
}
