# D7 operating system ![build status](https://github.com/Dentosal/rust_os/actions/workflows/ci.yml/badge.svg?branch=master)

Operating system for modern x86-64 computers, written in Rust.

## Current features:
* Multitasking: tickless event-driven round-robin scheduler
* Executable programs, in ELF format
* Capability-based security controls including IPC channels
* Keyboard input
* Virtual TTYs
* Disk IO:
    * ATA PIO
    * VirtIO-blk (Read only)
* Networking:
    * Drivers for NE2000 and RTL8139
    * IPv4 stack, supporting TCP, UDP, DNS, DHCP, ARP
* Services
    * Serviced - startup and service status queries
    * Netd - Manages network interfaces and sockets

## Roadmap items:
* Shell
* Virtual filesystem
* Automated test suite
* Porting software
    * Shell utilities
    * Text editor
    * Compilers
    * Self-hosting
* (Better) support for...
    * Filesystems:
        * ramfs
        * ext2
        * some network filesystem, possibly a custom one
    * NICs:
        * Intel E1000 driver
        * VirtIO-net driver
    * USB and Audio devices


# Development

This is a learning project. Currently code contributions are not accepted, as I'd like to learn to fix the problems myself. Forking the project is of course possible, if you'd like to develop something based on this.
Feel free to submit issues on GitHub if you find any bugs.

# Compiling and Running

Install deps:

#### Mac
```bash
brew install dosfstools mtools
# see the linux section below for the rest...
```

#### Linux

```bash
sudo apt-get install python3.7 python3.7-dev python3-pip git nasm ninja-build texinfo flex bison python-dev ncurses-dev cmake libssl-dev rustup dosfstools mtools -y
sudo python3.7 -m pip install --upgrade pip
sudo python3.7 -m pip install requests toml natsort
rustup component add rust-src
rustup component add rustfmt
git clone https://github.com/Dentosal/constcodegen.git /tmp/constcodegen || true
cd /tmp/constcodegen
git pull
PYTHON_SYS_EXECUTABLE=python3.7 cargo install --path . --force
cd -
```

Compile and run:

```bash
git clone https://github.com/Dentosal/rust_os.git && cd rust_os && ./autobuild.sh
```

If you don't have a Unix-like system, then you should probably get one, they are pretty awesome compared to old DOS systems or [Dentosal/rust_os](https://github.com/Dentosal/rust_os/). However, building on WSL is also possible.

## Local development

```bash
cargo fmt && ./autobuild.sh
```

# License
This project is licensed under the MIT license, which can be found in the file called LICENSE.
