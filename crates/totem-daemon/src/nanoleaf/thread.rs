//! Legacy LTPDU over CoAP. Wire reference: https://github.com/Jaano/nanoleaf_lights/blob/main/LTPDU.md
//! Each connection owns one continuous bidirectional CTR stream. On any exchange
//! error the caller discards the entire session before another request.
use super::*;
use aes::cipher::{KeyIvInit, StreamCipher};
use coap_lite::{CoapOption, MessageClass, MessageType, Packet, RequestType, ResponseType};
use rand_core::{OsRng, RngCore};
use sha1::{Digest, Sha1};
use tokio::net::UdpSocket;
use x25519_dalek::{EphemeralSecret, PublicKey};

type Cipher = ctr::Ctr128BE<aes::Aes128>;
const BAD: &str = "Invalid Nanoleaf Thread response";
const IO: &str = "Cannot reach the Thread light";
const AUTH: &str = "Thread light refused pairing. Check the printed code and address.";

fn push(buf: &mut Vec<u8>, tag: u16, bytes: &[u8]) {
    buf.extend(tag.to_be_bytes());
    buf.extend((bytes.len() as u16).to_be_bytes());
    buf.extend(bytes);
}

fn take<'a>(data: &mut &'a [u8], tag: u16) -> Result<&'a [u8]> {
    let [a, b, c, d, rest @ ..] = *data else {
        return Err(BAD);
    };
    if u16::from_be_bytes([*a, *b]) != tag {
        return Err(BAD);
    }
    let (value, tail) = rest
        .split_at_checked(u16::from_be_bytes([*c, *d]) as usize)
        .ok_or(BAD)?;
    *data = tail;
    Ok(value)
}

async fn exchange(
    socket: &UdpSocket,
    path: &str,
    method: RequestType,
    payload: Vec<u8>,
) -> Result<Vec<u8>> {
    let mut packet = Packet::new();
    packet.header.set_type(MessageType::Confirmable);
    packet.header.message_id = OsRng.next_u32() as u16;
    packet.header.code = MessageClass::Request(method);
    packet.set_token(OsRng.next_u64().to_be_bytes().to_vec());
    packet.add_option(CoapOption::UriPath, path.as_bytes().to_vec());
    packet.payload = payload;
    let wire = packet.to_bytes().map_err(|_| BAD)?;
    let mut buffer = [0; 1500];
    let mut acknowledged = false;
    for seconds in [2, 4] {
        if !acknowledged {
            socket.send(&wire).await.map_err(|_| IO)?;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
        while let Ok(size) = tokio::time::timeout_at(deadline, socket.recv(&mut buffer)).await {
            let response = Packet::from_bytes(&buffer[..size.map_err(|_| IO)?]).map_err(|_| BAD)?;
            let kind = response.header.get_type();
            if kind == MessageType::Acknowledgement {
                if response.header.message_id != packet.header.message_id {
                    continue;
                }
                if response.header.code == MessageClass::Empty {
                    acknowledged = true;
                    continue;
                }
            }
            if response.get_token() != packet.get_token() {
                continue;
            }
            if kind == MessageType::Confirmable {
                let mut ack = Packet::new();
                ack.header.set_type(MessageType::Acknowledgement);
                ack.header.code = MessageClass::Empty;
                ack.header.message_id = response.header.message_id;
                socket
                    .send(&ack.to_bytes().map_err(|_| BAD)?)
                    .await
                    .map_err(|_| IO)?;
            }
            if !matches!(
                response.header.code,
                MessageClass::Response(
                    ResponseType::Content | ResponseType::Changed | ResponseType::Created
                )
            ) {
                return Err("Thread light declined the request. Wait for any firmware update to finish and check the bulb address.");
            }
            return Ok(response.payload);
        }
    }
    Err(IO)
}

pub(super) struct Session {
    socket: UdpSocket,
    cipher: Cipher,
}

impl Session {
    async fn open(ip: IpAddr) -> Result<Self> {
        let socket = UdpSocket::bind("[::]:0").await.map_err(|_| IO)?;
        socket.connect((ip, 5683)).await.map_err(|_| IO)?;
        Self::handshake(socket).await
    }

    async fn handshake(socket: UdpSocket) -> Result<Self> {
        let private = EphemeralSecret::random_from_rng(OsRng);
        let mut hello = Vec::new();
        push(&mut hello, 0x101, PublicKey::from(&private).as_bytes());
        let reply = exchange(&socket, "nlsecure", RequestType::Post, hello).await?;
        let key: [u8; 32] = take(&mut reply.as_slice(), 0x101)?
            .try_into()
            .map_err(|_| BAD)?;
        let shared = private.diffie_hellman(&PublicKey::from(key));
        if !shared.was_contributory() {
            return Err(BAD);
        }
        // SHA-1 here is the legacy firmware's mandated key derivation.
        let derive = |label: &[u8]| {
            Sha1::new()
                .chain_update(label)
                .chain_update(shared.as_bytes())
                .finalize()
        };
        let cipher = Cipher::new_from_slices(
            &derive(b"AES-NL-OPENAPI-KEY")[..16],
            &derive(b"AES-NL-OPENAPI-IV")[..16],
        )
        .map_err(|_| BAD)?;
        Ok(Self { socket, cipher })
    }

    async fn encrypted(
        &mut self,
        path: &str,
        method: RequestType,
        mut payload: Vec<u8>,
    ) -> Result<Vec<u8>> {
        self.cipher.apply_keystream(&mut payload);
        let mut data = exchange(&self.socket, path, method, payload).await?;
        self.cipher.apply_keystream(&mut data);
        Ok(data)
    }

    async fn authenticate(&mut self, tag: u16, value: &[u8]) -> Result<[u8; 8]> {
        let mut payload = Vec::new();
        push(&mut payload, tag, value);
        let data = Zeroizing::new(
            self.encrypted("nlsecure", RequestType::Post, payload)
                .await?,
        );
        let mut rest = data.as_slice();
        // Some firmware acknowledges token authentication with an encrypted status.
        if tag == 0x104 && rest == [1, 0xf1, 0, 1, 0] {
            return value.try_into().map_err(|_| AUTH);
        }
        let token = take(&mut rest, 0x104).map_err(|_| AUTH)?;
        if !rest.is_empty() {
            return Err(AUTH);
        }
        token.try_into().map_err(|_| AUTH)
    }

    pub(super) async fn pair(ip: IpAddr, pin: &str) -> Result<String> {
        let digits = Zeroizing::new(pin.replace(['-', ' '], ""));
        if digits.len() != 8 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err("Enter the eight digits beside the HomeKit icon for this bulb.");
        }
        let mut session = Self::open(ip).await?;
        let token = session.authenticate(0x103, digits.as_bytes()).await?;
        Ok(format!("{:016x}", u64::from_be_bytes(token)))
    }

    pub(super) async fn connect(ip: IpAddr, key: &str) -> Result<Self> {
        let token = u64::from_str_radix(key, 16)
            .map_err(|_| AUTH)?
            .to_be_bytes();
        let mut session = Self::open(ip).await?;
        session.authenticate(0x104, &token).await?;
        Ok(session)
    }

    pub(super) async fn transfer(&mut self, changes: &[Change]) -> Result<Vec<u32>> {
        let mut payload = Vec::new();
        for (field, value) in changes {
            push(&mut payload, 1, field.path().as_bytes());
            let bytes = value.map(u16::to_be_bytes).unwrap_or_default();
            push(
                &mut payload,
                2,
                match value {
                    None => &[],
                    Some(_) if *field == Field::Power => &bytes[1..],
                    Some(_) => &bytes,
                },
            );
        }
        let method = if changes[0].1.is_some() {
            RequestType::Post
        } else {
            RequestType::Get
        };
        let data = self.encrypted("nlltpdu", method, payload).await?;
        parse(&data, changes)
    }
}

fn parse(mut data: &[u8], changes: &[Change]) -> Result<Vec<u32>> {
    let mut result = Vec::new();
    for (field, value) in changes {
        if take(&mut data, 1)? != field.path().as_bytes() {
            return Err(BAD);
        }
        let [0, body @ ..] = take(&mut data, 3)? else {
            return Err(BAD);
        };
        if value.is_none() {
            if !(1..=4).contains(&body.len()) {
                return Err(BAD);
            }
            result.push(body.iter().fold(0u32, |acc, b| acc << 8 | u32::from(*b)));
        }
    }
    if !data.is_empty() {
        return Err(BAD);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn simulated_bulb_pairs_authenticates_and_controls_one_stream() {
        let bulb = UdpSocket::bind("[::1]:0").await.unwrap();
        let controller = UdpSocket::bind("[::1]:0").await.unwrap();
        controller
            .connect(bulb.local_addr().unwrap())
            .await
            .unwrap();
        let peer = tokio::spawn(async move {
            let mut cipher: Option<Cipher> = None;
            for step in 0..5 {
                let mut buf = [0; 1024];
                let (n, addr) = bulb.recv_from(&mut buf).await.unwrap();
                let request = Packet::from_bytes(&buf[..n]).unwrap();
                let mut response = Packet::new();
                response.header.message_id = request.header.message_id;
                response.header.set_type(MessageType::Acknowledgement);
                response.header.code = MessageClass::Response(ResponseType::Changed);
                response.set_token(request.get_token().to_vec());
                let mut data = request.payload;
                if let Some(c) = &mut cipher {
                    c.apply_keystream(&mut data);
                }
                let mut bytes = data.as_slice();
                let out = &mut response.payload;
                match step {
                    0 => {
                        let public: [u8; 32] = take(&mut bytes, 0x101).unwrap().try_into().unwrap();
                        let secret = EphemeralSecret::random_from_rng(OsRng);
                        push(out, 0x101, PublicKey::from(&secret).as_bytes());
                        let shared = secret.diffie_hellman(&PublicKey::from(public));
                        let digest =
                            |label: &[u8]| Sha1::digest([label, shared.as_bytes()].concat());
                        cipher = Some(
                            Cipher::new_from_slices(
                                &digest(b"AES-NL-OPENAPI-KEY")[..16],
                                &digest(b"AES-NL-OPENAPI-IV")[..16],
                            )
                            .unwrap(),
                        );
                    }
                    1 => {
                        assert_eq!(take(&mut bytes, 0x103).unwrap(), b"12345678");
                        push(out, 0x104, b"mock-key");
                    }
                    2 => {
                        assert_eq!(take(&mut bytes, 0x104).unwrap(), b"mock-key");
                        push(out, 0x1f1, &[0]);
                    }
                    3 => {
                        assert_eq!(take(&mut bytes, 1).unwrap(), b"lb/0/oo");
                        assert_eq!(take(&mut bytes, 2).unwrap(), &[1]);
                        push(out, 1, b"lb/0/oo");
                        push(out, 3, &[0]);
                    }
                    _ => {
                        for value in [1u16, 50, 90, 25, 3000] {
                            let path = take(&mut bytes, 1).unwrap();
                            assert!(take(&mut bytes, 2).unwrap().is_empty());
                            push(out, 1, path);
                            let [hi, lo] = value.to_be_bytes();
                            push(out, 3, &[0, hi, lo]);
                        }
                    }
                }
                assert!(bytes.is_empty());
                if step != 0 {
                    cipher.as_mut().unwrap().apply_keystream(out);
                }
                bulb.send_to(&response.to_bytes().unwrap(), addr)
                    .await
                    .unwrap();
            }
        });
        let mut session = Session::handshake(controller).await.unwrap();
        let token = session.authenticate(0x103, b"12345678").await.unwrap();
        session.authenticate(0x104, &token).await.unwrap();
        session.transfer(&[(Power, Some(1))]).await.unwrap();
        assert_eq!(
            session.transfer(&READ).await.unwrap(),
            [1, 50, 90, 25, 3000]
        );
        peer.await.unwrap();
        assert!(parse(&[0, 1, 0, 9, 0], &READ).is_err());
    }
}
