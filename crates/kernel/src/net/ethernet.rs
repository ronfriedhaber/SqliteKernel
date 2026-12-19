use smoltcp::{
    phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken},
    time::Instant,
};

use super::MAX_FRAME;

/// An Ethernet driver moves complete frames without the Ethernet checksum.
pub trait EthernetDevice {
    fn mac_address(&self) -> [u8; 6];
    fn transmit(&mut self, frame: &[u8]) -> Result<(), &'static str>;
    fn receive(&mut self, frame: &mut [u8]) -> Result<Option<usize>, &'static str>;
}

pub(super) struct Ethernet<D> {
    driver: D,
    received: [u8; MAX_FRAME],
    pub(super) error: Option<&'static str>,
}

impl<D> Ethernet<D> {
    pub(super) fn new(driver: D) -> Self {
        Self {
            driver,
            received: [0; MAX_FRAME],
            error: None,
        }
    }
}

pub(super) struct Received<'a>(&'a [u8]);

impl RxToken for Received<'_> {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, receive: F) -> R {
        receive(self.0)
    }
}

pub(super) struct Transmit<'a, D>(&'a mut D, &'a mut Option<&'static str>);

impl<D: EthernetDevice> TxToken for Transmit<'_, D> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, fill: F) -> R {
        let mut frame = [0; MAX_FRAME];
        let frame = &mut frame[..len];
        let result = fill(frame);
        if let Err(error) = self.0.transmit(frame) {
            *self.1 = Some(error);
        }
        result
    }
}

impl<D: EthernetDevice> Device for Ethernet<D> {
    type RxToken<'a>
        = Received<'a>
    where
        D: 'a;
    type TxToken<'a>
        = Transmit<'a, D>
    where
        D: 'a;

    fn receive(&mut self, _: Instant) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        match self.driver.receive(&mut self.received) {
            Ok(Some(len)) => Some((
                Received(&self.received[..len]),
                Transmit(&mut self.driver, &mut self.error),
            )),
            Ok(None) => None,
            Err(error) => {
                self.error = Some(error);
                None
            }
        }
    }

    fn transmit(&mut self, _: Instant) -> Option<Self::TxToken<'_>> {
        Some(Transmit(&mut self.driver, &mut self.error))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut capabilities = DeviceCapabilities::default();
        capabilities.medium = Medium::Ethernet;
        capabilities.max_transmission_unit = MAX_FRAME;
        capabilities
    }
}
