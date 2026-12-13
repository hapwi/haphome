//! Matter Core 1.3 section 11.9, Network Commissioning on the root endpoint.
use super::*;
use crate::clusters::general_commissioning::{
    CountryCode, RegulatoryLocation, SetRegulatoryConfig,
};
use crate::im::{ClusterId, CommandId, CommandPath};

const NETWORK: ClusterId = ClusterId::new(0x31);

/// One secured Wi-Fi network. Only used during initial Bluetooth commissioning.
#[derive(Clone)]
pub struct WifiNetwork {
    ssid: Vec<u8>,
    password: Zeroizing<Vec<u8>>,
    country: CountryCode,
}

impl fmt::Debug for WifiNetwork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WifiNetwork(<redacted>)")
    }
}

impl WifiNetwork {
    /// Accept UTF-8 SSIDs and personal WPA passphrases. Spaces are significant.
    pub fn new(ssid: &str, password: &str, country: &str) -> Option<Self> {
        if !(1..=32).contains(&ssid.len()) || !(8..=63).contains(&password.len()) {
            return None;
        }
        Some(Self {
            ssid: ssid.as_bytes().to_vec(),
            password: Zeroizing::new(password.as_bytes().to_vec()),
            country: CountryCode::new(country)?,
        })
    }

    pub(super) fn region(&self) -> SetRegulatoryConfig {
        SetRegulatoryConfig {
            new_regulatory_config: RegulatoryLocation::Indoor,
            country_code: self.country,
            breadcrumb: 2,
        }
    }

    fn invoke(command: u32, fields: TlvStructure) -> NodeCommand {
        NodeCommand::Invoke {
            command: CommandData {
                path: CommandPath {
                    endpoint: ROOT_ENDPOINT,
                    cluster: NETWORK,
                    command: CommandId::new(command),
                },
                fields: Some(fields),
                command_ref: None,
            },
            timed: false,
        }
    }

    pub(super) fn add(&mut self) -> Result<NodeCommand, TlvError> {
        let fields = TlvStructure::new()
            .with_context(0, TlvValue::Bytes(self.ssid.clone()))?
            .with_context(1, TlvValue::Bytes(core::mem::take(&mut *self.password)))?
            .with_context(2, TlvValue::UInt(3))?;
        Ok(Self::invoke(2, fields))
    }

    pub(super) fn connect(&self) -> Result<NodeCommand, TlvError> {
        let fields = TlvStructure::new()
            .with_context(0, TlvValue::Bytes(self.ssid.clone()))?
            .with_context(1, TlvValue::UInt(4))?;
        Ok(Self::invoke(6, fields))
    }
}

pub(super) fn check_response(
    result: OpResult,
    step: CommissionStep,
) -> Result<(), ControllerError> {
    let expected = if step == CommissionStep::AddingWifi {
        5
    } else {
        7
    };
    let items = invoke_ok(result)?;
    let [InvokeResponseItem::Command(data)] = items.as_slice() else {
        return Err(ControllerError::UnexpectedResponse);
    };
    if data.path.endpoint != ROOT_ENDPOINT
        || data.path.cluster != NETWORK
        || data.path.command.get() != expected
    {
        return Err(ControllerError::UnexpectedResponse);
    }
    match data
        .fields
        .as_ref()
        .and_then(|f| f.context(0))
        .and_then(TlvValue::as_u64)
        .and_then(|v| u8::try_from(v).ok())
    {
        Some(0) => Ok(()),
        Some(code) => Err(ControllerError::CommissioningRefused { step, code }),
        None => Err(ControllerError::UnexpectedResponse),
    }
}
