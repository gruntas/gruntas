//! `e2e::DeviceSigner`: the one piece of gruntas-core's `e2e` that needs
//! the registry client, as gruntas-api's `RequestSigner`.

use gruntas_core::e2e::{DeviceId, SigningKey};

/// A device's signing key, signing the registry calls that act as the
/// device: gruntas-core's `DeviceSigner`, as `gruntas_api::Client::signed_by`
/// takes one. gruntas-api builds the lines; the key and the signature stay
/// in gruntas-core (R-E2E-2).
pub struct DeviceSigner(gruntas_core::e2e::DeviceSigner);

impl DeviceSigner {
    pub fn new(device: DeviceId, key: SigningKey) -> DeviceSigner {
        DeviceSigner(gruntas_core::e2e::DeviceSigner::new(device, key))
    }

    /// This signer, as the registry client takes one.
    pub fn shared(self) -> std::sync::Arc<dyn gruntas_api::client::RequestSigner> {
        std::sync::Arc::new(self)
    }
}

impl gruntas_api::client::RequestSigner for DeviceSigner {
    fn device(&self) -> String {
        self.0.device().to_string()
    }

    fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.0.sign(message)
    }
}
