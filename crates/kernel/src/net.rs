mod clock;
mod ethernet;
mod protocol;
mod tcp;
mod virtio;

pub use ethernet::EthernetDevice;
pub use tcp::SqlServer;
pub use virtio::VirtioNet;

const MAX_FRAME: usize = 1514;
