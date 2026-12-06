//! SCRAM-SHA-256 authentication for each newly opened native socket.

use super::conn::Conn;
use super::wire::{Res, protocol};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use mongodb::bson::raw::{RawBsonRef, RawDocument};
use mongodb::options::{AuthMechanism, Credential};
use ring::{digest, hmac, pbkdf2, rand};
use std::num::NonZeroU32;
use std::sync::Arc;

const MECHANISM: &str = "SCRAM-SHA-256";
const BAD_REPLY: &str = "invalid MongoDB SCRAM reply";

pub(super) struct Scram {
    user: String,
    password: Arc<str>,
    source: String,
}

impl Scram {
    pub(super) fn new(credentials: &Credential) -> Result<Self, String> {
        if !matches!(
            credentials.mechanism,
            None | Some(AuthMechanism::ScramSha256)
        ) || credentials
            .mechanism_properties
            .as_ref()
            .is_some_and(|p| !p.is_empty())
        {
            return Err("the native pool supports SCRAM-SHA-256 \
                authentication"
                .into());
        }
        let user = credentials
            .username
            .as_ref()
            .ok_or("SCRAM needs a username")?;
        let password = credentials
            .password
            .as_deref()
            .ok_or("SCRAM needs a password")?;
        let password = stringprep::saslprep(password);
        let normalized = password.map_err(|_| "invalid SCRAM password")?;
        let source = credentials.source.clone();
        Ok(Self {
            user: user.replace('=', "=3D").replace(',', "=2C"),
            password: Arc::from(normalized.as_ref()),
            source: source.unwrap_or_else(|| "admin".into()),
        })
    }

    pub(super) async fn authenticate(&self, conn: &mut Conn) -> Res<()> {
        let random: [u8; 24] = rand::generate(&rand::SystemRandom::new())
            .map_err(|_| protocol("could not generate MongoDB SCRAM nonce"))?
            .expose();
        let nonce = STANDARD.encode(random);
        let first = format!("n={},r={nonce}", self.user);
        let mut cmd = conn.begin();
        cmd.i32("saslStart", 1)?;
        cmd.str("mechanism", MECHANISM)?;
        cmd.binary("payload", 0, format!("n,,{first}").as_bytes())?;
        cmd.doc(
            "options",
            &mongodb::bson::doc! { "skipEmptyExchange": true },
        )?;
        cmd.str("$db", &self.source)?;
        cmd.finish()?;
        conn.round_trip().await?;
        let (id, done, server_first) = reply(conn.reply()?)?;
        if done {
            return Err(protocol(BAD_REPLY));
        }
        let challenge = Challenge::parse(server_first, &nonce)?;
        let password = Arc::clone(&self.password);
        let derive = move || challenge.prove(&first, &password);
        let (proof, key, message) = tokio::task::spawn_blocking(derive)
            .await
            .map_err(|_| protocol("MongoDB SCRAM key derivation failed"))?;

        let exchange = self.continue_with(conn, id, proof.as_bytes());
        let (received, done, final_reply) = exchange.await?;
        if received != id {
            return Err(protocol(BAD_REPLY));
        }
        let verifier = final_reply
            .strip_prefix("v=")
            .and_then(|value| STANDARD.decode(value).ok())
            .ok_or_else(|| protocol(BAD_REPLY))?;
        hmac::verify(&key, message.as_bytes(), &verifier).map_err(|_| {
            protocol(
                "MongoDB SCRAM server signature did not \
                match",
            )
        })?;
        if !done {
            let exchange = self.continue_with(conn, id, &[]);
            let (next_id, done, payload) = exchange.await?;
            if next_id != id || !done || !payload.is_empty() {
                return Err(protocol(BAD_REPLY));
            }
        }
        Ok(())
    }

    async fn continue_with<'a>(
        &self,
        conn: &'a mut Conn,
        id: i32,
        payload: &[u8],
    ) -> Res<(i32, bool, &'a str)> {
        let mut cmd = conn.begin();
        cmd.i32("saslContinue", 1)?;
        cmd.i32("conversationId", id)?;
        cmd.binary("payload", 0, payload)?;
        cmd.str("$db", &self.source)?;
        cmd.finish()?;
        conn.round_trip().await?;
        reply(conn.reply()?)
    }
}

fn reply(doc: &RawDocument) -> Res<(i32, bool, &str)> {
    if !matches!(
        doc.get("ok"),
        Ok(Some(
            RawBsonRef::Double(1.0) | RawBsonRef::Int32(1) | RawBsonRef::Int64(1)
        ))
    ) {
        return Err(protocol("MongoDB SCRAM authentication failed"));
    }
    let invalid = |_| protocol(BAD_REPLY);
    let id = doc.get_i32("conversationId").map_err(invalid)?;
    let done = doc.get_bool("done").map_err(invalid)?;
    let payload = doc.get_binary("payload").map_err(invalid)?;
    let message = std::str::from_utf8(payload.bytes);
    let message = message.map_err(|_| protocol(BAD_REPLY))?;
    Ok((id, done, message))
}

struct Challenge {
    message: String,
    nonce: String,
    salt: Vec<u8>,
    iterations: NonZeroU32,
}

impl Challenge {
    fn parse(message: &str, client_nonce: &str) -> Res<Self> {
        let mut fields = message.split(',');
        let invalid = || protocol(BAD_REPLY);
        let nonce = fields
            .next()
            .and_then(|field| field.strip_prefix("r="))
            .filter(|nonce| nonce.starts_with(client_nonce) && nonce.len() > client_nonce.len())
            .ok_or_else(invalid)?;
        let salt = fields
            .next()
            .and_then(|field| field.strip_prefix("s="))
            .and_then(|salt| STANDARD.decode(salt).ok())
            .filter(|salt| !salt.is_empty())
            .ok_or_else(invalid)?;
        let iterations = fields
            .next()
            .and_then(|field| field.strip_prefix("i="))
            .and_then(|iterations| iterations.parse::<NonZeroU32>().ok())
            // Bound work requested by the peer before the server has proved
            // its identity.
            .filter(|count| (4096..=1_000_000).contains(&count.get()))
            .ok_or_else(invalid)?;
        Ok(Self {
            message: message.into(),
            nonce: nonce.into(),
            salt,
            iterations,
        })
    }

    fn prove(self, first: &str, password: &str) -> (String, hmac::Key, String) {
        let client_final = format!("c=biws,r={}", self.nonce);
        let challenge = self.message;
        let message = format!("{first},{challenge},{client_final}");
        let mut salted = [0; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            self.iterations,
            &self.salt,
            password.as_bytes(),
            &mut salted,
        );
        let salted = hmac::Key::new(hmac::HMAC_SHA256, &salted);
        let client_key = hmac::sign(&salted, b"Client Key");
        let stored = digest::digest(&digest::SHA256, client_key.as_ref());
        let signature = hmac::sign(
            &hmac::Key::new(hmac::HMAC_SHA256, stored.as_ref()),
            message.as_bytes(),
        );
        let proof: Vec<_> = client_key
            .as_ref()
            .iter()
            .zip(signature.as_ref())
            .map(|(key, signature)| key ^ signature)
            .collect();
        let server_key = hmac::sign(&salted, b"Server Key");
        let key = hmac::Key::new(hmac::HMAC_SHA256, server_key.as_ref());
        (
            format!("{client_final},p={}", STANDARD.encode(proof)),
            key,
            message,
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn credentials_escape_the_user_and_prepare_the_password() {
        let credentials = Credential::builder()
            .username("a,b=c".to_owned())
            .password("I\u{00ad}X".to_owned())
            .build();
        let scram = Scram::new(&credentials).unwrap();
        assert_eq!(scram.user, "a=2Cb=3Dc");
        assert_eq!(&*scram.password, "IX");
        assert_eq!(scram.source, "admin");
        assert!(Scram::new(&Credential::default()).is_err());
        let mut unsupported = credentials;
        unsupported.mechanism = Some(AuthMechanism::ScramSha1);
        assert!(Scram::new(&unsupported).is_err());
    }

    #[test]
    fn challenge_rejects_invalid_parameters() {
        for message in [
            "r=wrong,s=c2FsdA==,i=4096",
            "r=client,s=c2FsdA==,i=4096",
            "r=client-peer,s=!,i=4096",
            "r=client-peer,s=,i=4096",
            "r=client-peer,s=c2FsdA==,i=4095",
            "r=client-peer,s=c2FsdA==,i=1000001",
        ] {
            assert!(Challenge::parse(message, "client").is_err(), "{message}");
        }
    }

    #[test]
    fn scram_sha256_matches_rfc_7677() {
        let nonce = "rOprNGfwEbeRWgbNEkqO";
        let server_nonce = "rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0";
        let challenge = Challenge::parse(
            &format!("r={server_nonce},s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096"),
            nonce,
        )
        .unwrap();
        let first = format!("n=user,r={nonce}");
        let (proof, key, message) = challenge.prove(&first, "pencil");
        assert_eq!(
            proof,
            format!(
                "c=biws,r={server_nonce},p=\
                dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ="
            )
        );
        let verifier = STANDARD
            .decode("6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=")
            .unwrap();
        assert!(hmac::verify(&key, message.as_bytes(), &verifier).is_ok());
    }
}
