//! Encryption for connections and SHA-256: `ring`, or `graviola`, which contains no C.

#[cfg(not(any(feature = "ring", feature = "graviola")))]
compile_error!("Yawl needs the feature `ring` (the default) or `graviola`");

/// Makes the chosen library that of all connections. `ureq` finds `ring` by itself.
pub(crate) fn install() {
    #[cfg(feature = "graviola")]
    {
        // An error only says that one was installed before.
        let _ = rustls_graviola::default_provider().install_default();
    }
}

#[cfg(feature = "graviola")]
use graviola::hashing::{Hash, HashContext};

/// A SHA-256 checksum of data that comes in pieces.
pub(crate) struct Sha256(
    #[cfg(feature = "graviola")] <graviola::hashing::Sha256 as Hash>::Context,
    #[cfg(not(feature = "graviola"))] ring::digest::Context,
);

impl Sha256 {
    pub(crate) fn new() -> Self {
        #[cfg(feature = "graviola")]
        return Self(graviola::hashing::Sha256::new());
        #[cfg(not(feature = "graviola"))]
        return Self(ring::digest::Context::new(&ring::digest::SHA256));
    }

    pub(crate) fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// The checksum in lowercase hexadecimal.
    pub(crate) fn finish(self) -> String {
        self.0
            .finish()
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::Sha256;

    #[test]
    fn checksum_of_pieces_matches_the_standard() {
        let mut digest = Sha256::new();
        digest.update(b"a");
        digest.update(b"bc");
        assert_eq!(
            digest.finish(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
