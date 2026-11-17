// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Advertising the link over DNS-SD, so a phone on the same network finds
//! this PC by name, as NWListener.Service does on the Mac. Windows 10 and
//! later have an mDNS responder of their own; this asks it to announce the
//! service (DnsServiceRegister) rather than running a second one.
//!
//! Like the Mac's, the service has no TXT keys: the phone learns the port
//! from the SRV record and everything else from the pairing code.

use super::protocol::SERVICE_TYPE;
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::Dns::*;
use windows::Win32::System::SystemInformation::{ComputerNameDnsHostname, GetComputerNameExW};

/// DnsServiceRegister's "it's under way" (DNS_REQUEST_PENDING).
const PENDING: u32 = 9506;
/// The loopback pseudo-interface, for a test copy that stays on this PC.
const LOOPBACK_INTERFACE: u32 = 1;

/// This PC's name, as in Settings → System → About.
pub fn computer_name() -> String {
    let mut size = 0u32;
    unsafe {
        let _ = GetComputerNameExW(ComputerNameDnsHostname, None, &mut size);
        let mut buf = vec![0u16; size as usize + 1];
        if GetComputerNameExW(ComputerNameDnsHostname, Some(PWSTR(buf.as_mut_ptr())), &mut size).is_ok() {
            let name = String::from_utf16_lossy(&buf[..size as usize]);
            if !name.is_empty() {
                return name;
            }
        }
    }
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

/// `name.local`, which Windows' own responder answers for this PC.
pub fn local_host_name() -> String {
    format!("{}.local", computer_name())
}

/// The full DNS-SD instance name, with the dots and backslashes in the
/// readable part escaped as RFC 6763 4.3 has it.
fn instance_name(name: &str) -> String {
    let escaped = name.replace('\\', "\\\\").replace('.', "\\.");
    format!("{escaped}.{SERVICE_TYPE}.local")
}

unsafe extern "system" fn registered(status: u32, _context: *const core::ffi::c_void, instance: *const DNS_SERVICE_INSTANCE) {
    if status == 0 {
        log::info!("Phone link: announced on the network");
    } else {
        log::warn!("Phone link: Windows couldn't announce it on the network (error {status}); pair with the code's address instead");
    }
    if !instance.is_null() {
        unsafe { DnsServiceFreeInstance(instance) };
    }
}

unsafe extern "system" fn deregistered(_status: u32, context: *const core::ffi::c_void, instance: *const DNS_SERVICE_INSTANCE) {
    unsafe {
        if !instance.is_null() && instance != context as *const DNS_SERVICE_INSTANCE {
            DnsServiceFreeInstance(instance);
        }
        if !context.is_null() {
            DnsServiceFreeInstance(context as *const DNS_SERVICE_INSTANCE);
        }
    }
}

/// The announcement; dropping it withdraws it.
pub struct Advert {
    instance: *mut DNS_SERVICE_INSTANCE,
    interface: u32,
}

// The instance is only touched by Windows' DNS client and our drop.
unsafe impl Send for Advert {}

impl Advert {
    pub fn start(name: &str, port: u16, loopback_only: bool) -> Option<Advert> {
        let interface = if loopback_only { LOOPBACK_INTERFACE } else { 0 };
        let service = HSTRING::from(instance_name(name));
        let host = HSTRING::from(local_host_name());
        unsafe {
            let instance = DnsServiceConstructInstance(
                &service,
                &host,
                None,
                None,
                port,
                0,
                0,
                0,
                std::ptr::null::<PCWSTR>(),
                std::ptr::null::<PCWSTR>(),
            );
            if instance.is_null() {
                log::warn!("Phone link: couldn't describe the service to announce");
                return None;
            }
            let request = DNS_SERVICE_REGISTER_REQUEST {
                Version: DNS_QUERY_REQUEST_VERSION1.0,
                InterfaceIndex: interface,
                pServiceInstance: instance,
                pRegisterCompletionCallback: Some(registered),
                pQueryContext: std::ptr::null_mut(),
                hCredentials: HANDLE::default(),
                unicastEnabled: false.into(),
            };
            let status = DnsServiceRegister(&request, None);
            if status != PENDING {
                log::warn!("Phone link: Windows wouldn't announce it on the network (error {status})");
                DnsServiceFreeInstance(instance);
                return None;
            }
            Some(Advert { instance, interface })
        }
    }
}

impl Drop for Advert {
    fn drop(&mut self) {
        unsafe {
            let request = DNS_SERVICE_REGISTER_REQUEST {
                Version: DNS_QUERY_REQUEST_VERSION1.0,
                InterfaceIndex: self.interface,
                pServiceInstance: self.instance,
                pRegisterCompletionCallback: Some(deregistered),
                // The instance is freed when Windows is done with it.
                pQueryContext: self.instance as *mut _,
                hCredentials: HANDLE::default(),
                unicastEnabled: false.into(),
            };
            if DnsServiceDeRegister(&request, None) != PENDING {
                DnsServiceFreeInstance(self.instance);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_instance_with_dots_escaped() {
        assert_eq!(instance_name("DESKTOP-1"), "DESKTOP-1._fnspeak-link._tcp.local");
        assert_eq!(instance_name("ryan.pc"), "ryan\\.pc._fnspeak-link._tcp.local");
    }

    #[test]
    fn knows_this_pcs_name() {
        assert!(!computer_name().is_empty());
        assert!(local_host_name().ends_with(".local"));
    }
}
