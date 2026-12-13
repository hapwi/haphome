//! Linux Matter commissioning over BlueZ. Matter Core 1.3 sections 4.18 and 5.4.
//! https://csa-iot.org/wp-content/uploads/2024/05/matter-1-3-core-specification.pdf#page=210
use bluer::{AdapterEvent, Device, DiscoveryFilter, DiscoveryTransport, Session, Uuid};
use futures_util::{pin_mut, StreamExt};
use std::{collections::HashMap, time::Duration};
use tokio::{
    sync::{mpsc, oneshot},
    time::{timeout, Instant},
};
use totem_adapter_sdk::{SdkError, SdkResult};
use totem_matter::onboarding::{Discriminator, OnboardingPayload};

const MATTER: Uuid = Uuid::from_u128(0x0000fff6_0000_1000_8000_00805f9b34fb);
const C1: Uuid = Uuid::from_u128(0x18ee2ef5_263d_4559_959f_4f9c429f9d11);
const C2: Uuid = Uuid::from_u128(0x18ee2ef5_263d_4559_959f_4f9c429f9d12);

fn unavailable(_: bluer::Error) -> SdkError {
    SdkError::handler(
        "bluetooth_unavailable",
        "Check Bluetooth and BlueZ on the Linux hub.",
    )
}

fn matches(data: &[u8], payload: &OnboardingPayload) -> bool {
    let [0, lo, hi, vl, vh, pl, ph, _, ..] = data else {
        return false;
    };
    let Ok(d) = Discriminator::new(u16::from_le_bytes([*lo, *hi & 15])) else {
        return false;
    };
    payload.discriminator().matches(d)
        && payload.vendor_product().is_none_or(|(v, p)| {
            v.get() == u16::from_le_bytes([*vl, *vh]) && p.get() == u16::from_le_bytes([*pl, *ph])
        })
}

async fn scan(payload: &OnboardingPayload) -> SdkResult<Device> {
    let session = Session::new().await.map_err(unavailable)?;
    let adapter = session.default_adapter().await.map_err(unavailable)?;
    if !adapter.is_powered().await.map_err(unavailable)? {
        return Err(SdkError::handler(
            "bluetooth_unavailable",
            "Turn on Bluetooth on the hub.",
        ));
    }
    adapter
        .set_discovery_filter(DiscoveryFilter {
            transport: DiscoveryTransport::Le,
            ..Default::default()
        })
        .await
        .map_err(unavailable)?;
    let events = adapter
        .discover_devices_with_changes()
        .await
        .map_err(unavailable)?;
    pin_mut!(events);
    let mut found = HashMap::new();
    let end = Instant::now() + Duration::from_secs(9);
    while let Ok(Some(event)) = tokio::time::timeout_at(end, events.next()).await {
        if let AdapterEvent::DeviceAdded(addr) = event {
            let device = adapter.device(addr).map_err(unavailable)?;
            if let Ok(Some(data)) = device.service_data().await {
                if data.get(&MATTER).is_some_and(|v| matches(v, payload))
                    && device.rssi().await.ok().flatten().is_some()
                {
                    found.insert(addr, device);
                }
            }
        }
    }
    if found.len() > 1 {
        return Err(SdkError::handler(
            "ambiguous_matter_device",
            "Only put one matching bulb in setup mode.",
        ));
    }
    found.into_values().next().ok_or_else(|| {
        SdkError::handler(
            "bluetooth_not_found",
            "No matching Matter device in Bluetooth setup mode.",
        )
    })
}

pub(super) struct Link {
    pub tx: mpsc::Sender<Vec<u8>>,
    pub rx: mpsc::Receiver<Vec<u8>>,
}

pub(super) async fn open(payload: &OnboardingPayload) -> SdkResult<Link> {
    let device = scan(payload).await?;
    if device.is_connected().await.map_err(unavailable)? {
        return Err(SdkError::handler(
            "bluetooth_busy",
            "The bulb is already connected over Bluetooth.",
        ));
    }
    let (tx, packets) = mpsc::channel(8);
    let (received, rx) = mpsc::channel(8);
    let (ready, wait) = oneshot::channel();
    tokio::spawn(async move {
        tokio::select! {
            _ = received.closed() => {}
            _ = timeout(Duration::from_secs(100), run(&device, packets, &received, ready)) => {}
        }
        let _ = device.disconnect().await;
    });
    wait.await.map_err(|_| {
        SdkError::handler(
            "bluetooth_connect",
            "Could not open the Matter Bluetooth connection.",
        )
    })?;
    Ok(Link { tx, rx })
}

async fn run(
    device: &Device,
    mut packets: mpsc::Receiver<Vec<u8>>,
    received: &mpsc::Sender<Vec<u8>>,
    ready: oneshot::Sender<()>,
) -> Result<(), ()> {
    device.connect().await.map_err(|_| ())?;
    let mut chars = HashMap::new();
    for service in device.services().await.map_err(|_| ())? {
        if service.uuid().await.ok() == Some(MATTER) {
            for c in service.characteristics().await.map_err(|_| ())? {
                chars.insert(c.uuid().await.map_err(|_| ())?, c);
            }
        }
    }
    let write = chars.get(&C1).ok_or(())?;
    let indicate = chars.get(&C2).ok_or(())?;
    // BlueR exposes the usable characteristic payload, excluding the ATT header.
    let mtu = write.mtu().await.unwrap_or(20).clamp(20, 244) as u16 + 3;
    let [lo, hi] = mtu.to_le_bytes();
    write
        .write(&[0x65, 0x6c, 4, 0, 0, 0, lo, hi, 6])
        .await
        .map_err(|_| ())?;
    let incoming = indicate.notify().await.map_err(|_| ())?;
    pin_mut!(incoming);
    let handshake = incoming.next().await.ok_or(())?;
    let mut btp = Btp::new(&handshake, mtu)?;
    ready.send(()).map_err(|_| ())?;
    let mut queued = std::collections::VecDeque::new();
    loop {
        while btp.outstanding < btp.window.saturating_sub(1) {
            let Some(fragment) = queued.pop_front() else {
                break;
            };
            write.write(&btp.frame(fragment)).await.map_err(|_| ())?;
        }
        tokio::select! {
            packet = packets.recv(), if queued.is_empty() => {
                let bytes = packet.ok_or(())?;
                queued.extend(btp.fragments(&bytes)?);
            }
            frame = incoming.next() => {
                if let Some(message) = btp.receive(&frame.ok_or(())?)? {
                    received.try_send(message).map_err(|_| ())?;
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(150)), if btp.ack_due && btp.outstanding < btp.window => {
                write.write(&btp.frame(vec![0])).await.map_err(|_| ())?;
            }
        }
    }
}

// The handshake response has implicit sequence zero. A standalone ACK consumes
// a window slot too. Reserve the last slot for it to avoid a duplex deadlock.
struct Btp {
    size: usize,
    window: u8,
    tx: u8,
    rx: u8,
    outstanding: u8,
    ack: Option<u8>,
    ack_due: bool,
    partial: Option<(usize, Vec<u8>)>,
}

impl Btp {
    fn new(response: &[u8], mtu: u16) -> Result<Self, ()> {
        let [0x65, 0x6c, 4, lo, hi, window] = response else {
            return Err(());
        };
        let size = u16::from_le_bytes([*lo, *hi]);
        if !(20..=mtu - 3).contains(&size) || !(2..=6).contains(window) {
            return Err(());
        }
        Ok(Self {
            size: usize::from(size),
            window: *window,
            tx: 0,
            rx: 1,
            outstanding: 0,
            ack: Some(0),
            ack_due: false,
            partial: None,
        })
    }

    fn fragments(&self, message: &[u8]) -> Result<Vec<Vec<u8>>, ()> {
        let len = u16::try_from(message.len()).map_err(|_| ())?;
        if len == 0 || len > 4096 {
            return Err(());
        }
        let mut result = Vec::new();
        let mut rest = message;
        while !rest.is_empty() {
            let mut part = if result.is_empty() {
                let [a, b] = len.to_le_bytes();
                vec![1, a, b]
            } else {
                vec![2]
            };
            let (body, tail) = rest.split_at(rest.len().min(self.size - part.len() - 2));
            part.extend(body);
            if tail.is_empty() {
                part[0] |= 4;
            }
            result.push(part);
            rest = tail;
        }
        Ok(result)
    }

    fn frame(&mut self, mut part: Vec<u8>) -> Vec<u8> {
        part.insert(1, self.tx);
        if let Some(n) = self.ack.take() {
            part[0] |= 8;
            part.insert(1, n);
            self.ack_due = false;
        }
        self.tx = self.tx.wrapping_add(1);
        self.outstanding += 1;
        part
    }

    fn receive(&mut self, frame: &[u8]) -> Result<Option<Vec<u8>>, ()> {
        if frame.len() > self.size {
            return Err(());
        }
        let (&flags, mut data) = frame.split_first().ok_or(())?;
        if flags & 0xf0 != 0 {
            return Err(());
        }
        if flags & 8 != 0 {
            let (&n, rest) = data.split_first().ok_or(())?;
            let remaining = self.tx.wrapping_sub(n).wrapping_sub(1);
            if remaining >= self.outstanding {
                return Err(());
            }
            self.outstanding = remaining;
            data = rest;
        }
        let (&seq, rest) = data.split_first().ok_or(())?;
        if seq != self.rx {
            return Err(());
        }
        self.rx = self.rx.wrapping_add(1);
        self.ack = Some(seq);
        if flags == 8 && rest.is_empty() {
            return Ok(None);
        }
        self.ack_due = true;
        data = match (flags & 3, self.partial.is_some(), rest) {
            (1, false, [lo, hi, body @ ..]) => {
                let len = usize::from(u16::from_le_bytes([*lo, *hi]));
                if !(1..=4096).contains(&len) {
                    return Err(());
                }
                self.partial = Some((len, Vec::with_capacity(len)));
                body
            }
            (2, true, body) => body,
            _ => return Err(()),
        };
        let (len, bytes) = self.partial.as_mut().ok_or(())?;
        bytes.extend(data);
        if data.is_empty() || bytes.len() > *len || (bytes.len() == *len) != (flags & 4 != 0) {
            return Err(());
        }
        Ok(if flags & 4 != 0 {
            self.partial.take().map(|(_, v)| v)
        } else {
            None
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn btp_reassembles_and_checks_sequences() {
        let mut b = Btp::new(&[0x65, 0x6c, 4, 20, 0, 6], 23).unwrap();
        let parts = b.fragments(&[3; 32]).unwrap();
        assert_eq!(parts.len(), 2);
        let first = b.frame(parts[0].clone());
        assert_eq!(&first[..5], &[9, 0, 0, 32, 0]);
        assert_eq!(b.receive(&[9, 0, 1, 3, 0, 42]), Ok(None));
        assert_eq!(b.receive(&[6, 2, 43, 44]), Ok(Some(vec![42, 43, 44])));
        assert!(b.receive(&[5, 2, 1, 0, 0]).is_err());
        assert!(Btp::new(&[0x65, 0x6c, 4, 250, 0, 6], 23).is_err());
    }
}
