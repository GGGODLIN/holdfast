//! Tells when a network device comes or goes, so that a new tap is watched before its machine runs.

use std::io;
use std::mem;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

pub struct Links(OwnedFd);

impl Links {
    pub fn open() -> io::Result<Self> {
        // SAFETY: a plain call; its answer is checked before it is owned.
        let socket =
            unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_ROUTE) };
        if socket < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: it was opened above and nobody else has it.
        let socket = unsafe { OwnedFd::from_raw_fd(socket) };
        // SAFETY: all zeros is a valid address of this kind.
        let mut address: libc::sockaddr_nl = unsafe { mem::zeroed() };
        address.nl_family = libc::AF_NETLINK as u16;
        address.nl_groups = libc::RTMGRP_LINK as u32;
        // SAFETY: the address lives through the call and its size is its own.
        let bound = unsafe {
            libc::bind(
                socket.as_raw_fd(),
                std::ptr::from_ref(&address).cast(),
                mem::size_of::<libc::sockaddr_nl>() as u32,
            )
        };
        if bound < 0 { Err(io::Error::last_os_error()) } else { Ok(Self(socket)) }
    }

    /// Waits until some device changed. What changed is not said: more may have, and all are looked at anyway.
    pub fn wait(&self) -> io::Result<()> {
        let mut told = [0u8; 8192];
        // SAFETY: the buffer is as long as is said.
        let read = unsafe { libc::recv(self.0.as_raw_fd(), told.as_mut_ptr().cast(), told.len(), 0) };
        let error = io::Error::last_os_error();
        // Too many at once: some went untold, which says as much.
        if read < 0 && error.raw_os_error() != Some(libc::ENOBUFS) { Err(error) } else { Ok(()) }
    }
}
