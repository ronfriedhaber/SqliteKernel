use smoltcp::{
    iface::{Config, Interface, SocketHandle, SocketSet, SocketStorage},
    socket::tcp,
    wire::{EthernetAddress, IpCidr, Ipv4Address},
};
use sqlite_vfs::Database;

use super::{EthernetDevice, clock::Clock, ethernet::Ethernet, protocol::SqlProtocol};

const PORT: u16 = 9000;

pub struct SqlServer<'a, D> {
    ethernet: Ethernet<D>,
    clock: Clock,
    interface: Interface,
    sockets: SocketSet<'a>,
    handle: SocketHandle,
    protocol: SqlProtocol,
}

impl<'a, D: EthernetDevice> SqlServer<'a, D> {
    pub fn new(
        driver: D,
        rx: &'a mut [u8],
        tx: &'a mut [u8],
        storage: &'a mut [SocketStorage<'a>],
    ) -> Result<Self, &'static str> {
        let clock = Clock::start().ok_or("Cannot calibrate the network clock")?;
        let mac = EthernetAddress(driver.mac_address());
        let mut ethernet = Ethernet::new(driver);
        let mut interface = Interface::new(Config::new(mac.into()), &mut ethernet, clock.now());
        let ip = Ipv4Address::new(10, 0, 2, 15);
        interface.update_ip_addrs(|addresses| addresses.push(IpCidr::new(ip.into(), 24)).unwrap());
        let mut sockets = SocketSet::new(storage);
        let mut socket = tcp::Socket::new(tcp::SocketBuffer::new(rx), tcp::SocketBuffer::new(tx));
        socket
            .listen(PORT)
            .map_err(|_| "Cannot listen on the SQL port")?;
        let handle = sockets.add(socket);
        Ok(Self {
            ethernet,
            clock,
            interface,
            sockets,
            handle,
            protocol: SqlProtocol::new(),
        })
    }

    pub fn poll(&mut self, db: &mut Database<'_>) -> Result<(), &'static str> {
        self.interface
            .poll(self.clock.now(), &mut self.ethernet, &mut self.sockets);
        if let Some(error) = self.ethernet.error.take() {
            return Err(error);
        }
        let socket = self.sockets.get_mut::<tcp::Socket>(self.handle);
        if !socket.is_open() {
            self.protocol.clear();
            return socket
                .listen(PORT)
                .map_err(|_| "Cannot reopen the SQL port");
        }
        let output = self.protocol.pending();
        if !output.is_empty() {
            if socket.can_send() {
                let sent = socket.send_slice(output).map_err(|_| "TCP send failed")?;
                self.protocol.advance(sent);
            }
        } else if socket.can_recv() {
            socket
                .recv(|bytes| (self.protocol.receive(bytes, db), ()))
                .map_err(|_| "TCP receive failed")?;
        } else if socket.state() == tcp::State::CloseWait {
            socket.close();
        }
        Ok(())
    }
}
