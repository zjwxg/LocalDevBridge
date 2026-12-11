use std::net::Ipv4Addr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Network {
    pub ip: Ipv4Addr,
    prefix: u8,
}

impl Network {
    pub fn new(ip: Ipv4Addr, prefix: u8) -> Option<Self> {
        (prefix > 0 && prefix <= 32 && !ip.is_unspecified() && !ip.is_loopback()
            && !ip.is_link_local() && !ip.is_multicast() && !ip.is_broadcast())
            .then_some(Self { ip, prefix })
    }

    pub fn subnet(self) -> String {
        let mask = u32::MAX << (32 - self.prefix);
        format!("{}/{}", Ipv4Addr::from(u32::from(self.ip) & mask), self.prefix)
    }
}

#[cfg(windows)]
pub fn detect() -> Option<Network> {
    use std::{mem, ptr};
    use windows_sys::Win32::{
        Foundation::ERROR_BUFFER_OVERFLOW,
        NetworkManagement::{
            IpHelper::{
                GetAdaptersAddresses, GetIfEntry2, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST,
                GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, IF_TYPE_ETHERNET_CSMACD,
                IF_TYPE_IEEE80211, IP_ADAPTER_ADDRESSES_LH, MIB_IF_ROW2,
            },
            Ndis::IfOperStatusUp,
        },
        Networking::WinSock::{IpDadStatePreferred, AF_INET, SOCKADDR_IN},
    };

    const HARDWARE_INTERFACE: u8 = 1;
    let mut size = 15_000;
    let mut buffer = Vec::<u64>::new();
    for _ in 0..3 {
        buffer.resize((size as usize).div_ceil(mem::size_of::<u64>()), 0);
        let first = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        let status = unsafe {
            GetAdaptersAddresses(AF_INET as u32, GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST
                | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER, ptr::null(), first, &mut size)
        };
        if status == ERROR_BUFFER_OVERFLOW {
            continue;
        }
        if status != 0 {
            return None;
        }
        let mut next = first;
        let mut candidates = Vec::new();
        while let Some(adapter) = unsafe { next.as_ref() } {
            next = adapter.Next;
            if adapter.OperStatus != IfOperStatusUp
                || !matches!(adapter.IfType, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211)
            {
                continue;
            }
            let mut row = MIB_IF_ROW2 { InterfaceLuid: adapter.Luid, ..Default::default() };
            if unsafe { GetIfEntry2(&mut row) } != 0
                || row.InterfaceAndOperStatusFlags._bitfield & HARDWARE_INTERFACE == 0
            {
                continue;
            }
            let mut next_address = adapter.FirstUnicastAddress;
            while let Some(unicast) = unsafe { next_address.as_ref() } {
                next_address = unicast.Next;
                if unicast.DadState != IpDadStatePreferred || unicast.Address.lpSockaddr.is_null()
                    || unicast.Address.iSockaddrLength < mem::size_of::<SOCKADDR_IN>() as i32
                    || unsafe { (*unicast.Address.lpSockaddr).sa_family } != AF_INET
                {
                    continue;
                }
                let address = unsafe { &*unicast.Address.lpSockaddr.cast::<SOCKADDR_IN>() };
                let ip = Ipv4Addr::from(unsafe { address.sin_addr.S_un.S_addr }.to_ne_bytes());
                if let Some(network) = Network::new(ip, unicast.OnLinkPrefixLength) {
                    candidates.push((adapter.FirstGatewayAddress.is_null(), adapter.Ipv4Metric, network));
                }
            }
        }
        return candidates.into_iter().min_by_key(|&(no_gateway, metric, network)| {
            (no_gateway, metric, network.ip)
        }).map(|(_, _, network)| network);
    }
    None
}

#[cfg(unix)]
pub fn detect() -> Option<Network> {
    use std::{ffi::CStr, net::UdpSocket, ptr};

    let mut first = ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut first) } != 0 {
        return None;
    }
    let preferred = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok().and_then(|socket| {
        socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
        Some(socket.local_addr().ok()?.ip())
    });
    let mut candidates = Vec::new();
    let mut next = first;
    while let Some(interface) = unsafe { next.as_ref() } {
        next = interface.ifa_next;
        let ready = (libc::IFF_UP | libc::IFF_RUNNING) as u32;
        if interface.ifa_flags & ready != ready || interface.ifa_addr.is_null()
            || interface.ifa_netmask.is_null() || interface.ifa_name.is_null()
            || unsafe { (*interface.ifa_addr).sa_family } as i32 != libc::AF_INET
        {
            continue;
        }
        let name = unsafe { CStr::from_ptr(interface.ifa_name) }.to_string_lossy();
        #[cfg(target_os = "macos")]
        let physical = name.strip_prefix("en").is_some_and(|number| number.parse::<u32>().is_ok());
        #[cfg(target_os = "linux")]
        let physical = std::path::Path::new("/sys/class/net").join(name.as_ref()).join("device").exists();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let physical = interface.ifa_flags & (libc::IFF_LOOPBACK | libc::IFF_POINTOPOINT) as u32 == 0;
        if !physical {
            continue;
        }
        let address = unsafe { &*interface.ifa_addr.cast::<libc::sockaddr_in>() };
        let mask = unsafe { &*interface.ifa_netmask.cast::<libc::sockaddr_in>() };
        let ip = Ipv4Addr::from(address.sin_addr.s_addr.to_ne_bytes());
        let prefix = u32::from_be(mask.sin_addr.s_addr).leading_ones() as u8;
        if let Some(network) = Network::new(ip, prefix) {
            candidates.push(network);
        }
    }
    unsafe { libc::freeifaddrs(first) };
    candidates.into_iter().min_by_key(|network| (preferred != Some(network.ip.into()), network.ip))
}
