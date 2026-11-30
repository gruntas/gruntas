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

    /// gruntas-api builds every signing input with the registry's label
    /// line first, so the core's refusal is never met here.
    fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.0.sign(message).expect("gruntas-api's signing input begins with the registry label")
    }
}

#[cfg(test)]
mod tests {
    /// The label gruntas-api writes first is the one the core's signer
    /// takes, so `sign` above never meets the refusal.
    #[test]
    fn the_registry_clients_label_is_the_one_the_core_signs() {
        assert_eq!(format!("{}\n", gruntas_api::client::REGISTRY_V2_LABEL).as_bytes(), gruntas_core::e2e::REGISTRY_REQUEST_LABEL);
    }
}
