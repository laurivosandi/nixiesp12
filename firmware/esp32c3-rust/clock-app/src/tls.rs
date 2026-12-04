//! TLS 1.3 provider with WebPKI chain, SAN hostname, validity and handshake verification.
//! RustCrypto supplies ECDSA primitives; the embedded client deliberately supports
//! the ECDSA ISRG Root X2 chain used by Open-Meteo. Other chains fail closed.
use embedded_tls::{
    Aes128GcmSha256, CertificateEntryRef, CertificateRef, CertificateVerifyRef, CryptoProvider,
    SignatureScheme, TlsError, TlsVerifier,
};
use heapless::{String, Vec};
use pki_types::{
    AlgorithmIdentifier, CertificateDer, InvalidSignature, ServerName,
    SignatureVerificationAlgorithm, UnixTime, alg_id,
};
use sha2::{Digest, Sha256};
use webpki::{EndEntityCert, KeyUsage, anchor_from_trusted_cert};

const ROOT: &[u8] = include_bytes!("../certs/isrg-root-x2.der");
#[derive(Debug)]
struct Ecdsa256;
#[derive(Debug)]
struct Ecdsa384;
impl SignatureVerificationAlgorithm for Ecdsa256 {
    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::ECDSA_P256
    }
    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::ECDSA_SHA256
    }
    fn verify_signature(
        &self,
        key: &[u8],
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), InvalidSignature> {
        use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
        VerifyingKey::from_sec1_bytes(key)
            .map_err(|_| InvalidSignature)?
            .verify(
                message,
                &Signature::from_der(signature).map_err(|_| InvalidSignature)?,
            )
            .map_err(|_| InvalidSignature)
    }
}
impl SignatureVerificationAlgorithm for Ecdsa384 {
    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::ECDSA_P384
    }
    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::ECDSA_SHA384
    }
    fn verify_signature(
        &self,
        key: &[u8],
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), InvalidSignature> {
        use p384::ecdsa::{Signature, VerifyingKey, signature::Verifier};
        VerifyingKey::from_sec1_bytes(key)
            .map_err(|_| InvalidSignature)?
            .verify(
                message,
                &Signature::from_der(signature).map_err(|_| InvalidSignature)?,
            )
            .map_err(|_| InvalidSignature)
    }
}
static P256: Ecdsa256 = Ecdsa256;
static P384: Ecdsa384 = Ecdsa384;

pub struct Verifier {
    pub epoch: u64,
    host: String<64>,
    leaf: Vec<u8, 2048>,
    transcript: Option<Sha256>,
}
impl Verifier {
    pub fn new(epoch: u64) -> Self {
        Self {
            epoch,
            host: String::new(),
            leaf: Vec::new(),
            transcript: None,
        }
    }
}
impl TlsVerifier<Aes128GcmSha256> for Verifier {
    fn set_hostname_verification(&mut self, hostname: &str) -> Result<(), TlsError> {
        self.host = String::try_from(hostname).map_err(|_| TlsError::InsufficientSpace)?;
        Ok(())
    }
    fn verify_certificate(
        &mut self,
        transcript: &Sha256,
        cert: CertificateRef<'_>,
    ) -> Result<(), TlsError> {
        let Some(CertificateEntryRef::X509(leaf)) = cert.entries.first() else {
            return Err(TlsError::InvalidCertificate);
        };
        let leaf_der = CertificateDer::from(*leaf);
        let entity =
            EndEntityCert::try_from(&leaf_der).map_err(|_| TlsError::InvalidCertificate)?;
        let mut intermediates: Vec<CertificateDer<'_>, 7> = Vec::new();
        for entry in cert.entries.iter().skip(1) {
            if let CertificateEntryRef::X509(der) = entry {
                intermediates
                    .push(CertificateDer::from(*der))
                    .map_err(|_| TlsError::InsufficientSpace)?;
            }
        }
        let root = CertificateDer::from(ROOT);
        let anchor = anchor_from_trusted_cert(&root).map_err(|_| TlsError::InvalidCertificate)?;
        let now = UnixTime::since_unix_epoch(core::time::Duration::from_secs(self.epoch));
        entity
            .verify_for_usage(
                &[&P256, &P384],
                &[anchor],
                &intermediates,
                now,
                KeyUsage::server_auth(),
                None,
                None,
            )
            .map_err(|_| TlsError::InvalidCertificate)?;
        let name =
            ServerName::try_from(self.host.as_str()).map_err(|_| TlsError::InvalidCertificate)?;
        entity
            .verify_is_valid_for_subject_name(&name)
            .map_err(|_| TlsError::InvalidCertificate)?;
        self.leaf = Vec::from_slice(leaf).map_err(|_| TlsError::InsufficientSpace)?;
        self.transcript = Some(transcript.clone());
        Ok(())
    }
    fn verify_signature(&mut self, verify: CertificateVerifyRef<'_>) -> Result<(), TlsError> {
        let hash = self
            .transcript
            .take()
            .ok_or(TlsError::InvalidCertificate)?
            .finalize();
        let mut message: Vec<u8, 146> = Vec::new();
        message
            .resize(64, 0x20)
            .map_err(|_| TlsError::InsufficientSpace)?;
        message
            .extend_from_slice(b"TLS 1.3, server CertificateVerify\0")
            .map_err(|_| TlsError::InsufficientSpace)?;
        message
            .extend_from_slice(&hash)
            .map_err(|_| TlsError::InsufficientSpace)?;
        let der = CertificateDer::from(self.leaf.as_slice());
        let entity = EndEntityCert::try_from(&der).map_err(|_| TlsError::InvalidCertificate)?;
        let algorithm: &dyn SignatureVerificationAlgorithm = match verify.signature_scheme {
            SignatureScheme::EcdsaSecp256r1Sha256 => &P256,
            SignatureScheme::EcdsaSecp384r1Sha384 => &P384,
            _ => return Err(TlsError::InvalidSignature),
        };
        entity
            .verify_signature(algorithm, &message, verify.signature)
            .map_err(|_| TlsError::InvalidSignature)
    }
}

pub struct Provider<R> {
    pub rng: R,
    pub verifier: Verifier,
}
impl<R: embedded_tls::CryptoRngCore> CryptoProvider for Provider<R> {
    type CipherSuite = Aes128GcmSha256;
    type Signature = p256::ecdsa::DerSignature;
    fn rng(&mut self) -> impl embedded_tls::CryptoRngCore {
        &mut self.rng
    }
    fn verifier(&mut self) -> Result<&mut impl TlsVerifier<Self::CipherSuite>, TlsError> {
        Ok(&mut self.verifier)
    }
}
