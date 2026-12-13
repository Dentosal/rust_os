#![no_std]

#![deny(unused_must_use)]

#[macro_use]
extern crate alloc;

use alloc::vec::Vec;
use alloc::string::String;

#[macro_use]
extern crate libd7;

use libd7::{
    net::{tcp, Ipv4Addr, SocketAddr},
    service,
    fs,
    syscall,
};

#[unsafe(no_mangle)]
fn main() -> u64 {
    // Wait until netd is available
    println!("Wait for netd >");
    service::wait_for_one("netd");
    println!("Wait for netd <");

    if let Err(err) = main_inner() {
        println!("Error: {:?}", err);
        return 1;
    }

    return 0;
}

fn main_inner() -> Result<(), tcp::Error> {
    println!("Listen");
    let socket = tcp::Listener::bind(SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), 80))?;

    while let Ok((client, addr)) = socket.accept() {
        // TODO: move this to another thread if we ever support those
        
        println!("New connection from {}", addr);
        if let Err(err) = session(&client) {
            println!("Client {} error: {:?}", addr, err);
        }
        println!("Connection from {} closed", addr);
    }

    Ok(())
}

/// Remote shell session
fn session(client: &tcp::Stream) -> Result<(), tcp::Error> {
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

        // Send back every complete line, keep the incomplete tail buffered
        if let Some(last_nl) = pending.iter().rposition(|&b| b == b'\n') {
            let rest = pending.split_off(last_nl + 1);
            run_command(&pending, |s| {
                client.send(s.as_bytes())
            })?;
            pending = rest;
        }
    }
}

enum AfterCommand {
    Continue,
    Exit,
}

/// Returns error iff the closure fails, other errors reported in text through it
fn run_command<F: Fn(String) -> Result<(), E>, E>(cmd: &[u8], f: F) -> Result<AfterCommand, E> {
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
    match cmd.as_str() {
        "exit" => return Ok(AfterCommand::Exit),
        _ => {}
    }
    
    match fs::read(&format!("/bin/{}", cmd)) {
        Ok(image) => {
            let pid = match syscall::exec(&image, &args) {
                Ok(pid) => pid,
                Err(err) => {
                    // TODO: case-by-case messages?
                    f(format!("Command failed to start: {}: {:?}\n", cmd, err))?;
                    return Ok(AfterCommand::Continue);
                }
            };

            // TODO: IO redirect
            f(format!("Started {} as {}\n", cmd, pid))?;
            Ok(AfterCommand::Continue)
        },
        Err(err) => {
            // TODO: case-by-case messages
            f(format!("Command not found: {}: {:?}\n", cmd, err))?;
            Ok(AfterCommand::Continue)
        }
    }
}
