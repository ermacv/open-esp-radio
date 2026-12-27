//! CCMP-128 CCM: eight-byte MIC, thirteen-byte nonce, two-byte body length,
//! over the caller's AES-128 engine (`oer_portable_crypto_modes::ccm`). The temporal key is
//! loaded for one frame and erased from the engine when the frame is done.
use oer_portable_crypto_contracts_engine::{Aes128Key, block::Aes128Engine};
use oer_portable_crypto_modes::ccm::CcmError;
use oer_protocols_ieee80211_wire::ccmp::protected::CcmpAad as Aad;

pub(crate) const MIC_LEN: usize = 8;
pub(crate) const NONCE_LEN: usize = oer_portable_crypto_modes::ccm::NONCE_LEN;

pub(crate) fn seal<E: Aes128Engine>(
    engine: &mut E,
    key: &Aes128Key,
    nonce: &[u8; NONCE_LEN],
    aad: &Aad,
    body: &mut [u8],
) -> Result<[u8; MIC_LEN], CcmError<E::Stop>> {
    engine
        .with_key(key, |keyed| {
            oer_portable_crypto_modes::ccm::seal(keyed, nonce, aad.as_bytes(), body)
        })
        .map_err(CcmError::Engine)?
}

pub(crate) fn open<E: Aes128Engine>(
    engine: &mut E,
    key: &Aes128Key,
    nonce: &[u8; NONCE_LEN],
    aad: &Aad,
    body: &mut [u8],
    mic: [u8; MIC_LEN],
) -> Result<(), CcmError<E::Stop>> {
    engine
        .with_key(key, |keyed| {
            oer_portable_crypto_modes::ccm::open(keyed, nonce, aad.as_bytes(), body, &mic)
        })
        .map_err(CcmError::Engine)?
}
