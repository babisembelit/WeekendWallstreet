//! A minimal Solana client for one job: send an SPL Memo transaction and read
//! it back. Built by hand (legacy message, ed25519 signature, JSON-RPC) to
//! avoid the full Solana SDK. The keypair never leaves this process.

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};

/// SPL Memo program v2.
pub const MEMO_PROGRAM: &str = "MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr";

const MAINNET_GENESIS: &str = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
const DEVNET_GENESIS: &str = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
const TESTNET_GENESIS: &str = "4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY";

pub struct Rpc {
    url: String,
    http: reqwest::Client,
}

/// A keypair in the Solana CLI's JSON format: 64 numbers, secret then public.
pub fn keypair_from_json(text: &str) -> Result<SigningKey> {
    let bytes: Vec<u8> =
        serde_json::from_str(text.trim()).context("keypair must be a JSON array of 64 bytes")?;
    let bytes: [u8; 64] = bytes
        .try_into()
        .map_err(|_| anyhow!("keypair must be 64 bytes"))?;
    SigningKey::from_keypair_bytes(&bytes).map_err(|_| anyhow!("keypair halves do not match"))
}

pub fn pubkey(k: &SigningKey) -> String {
    bs58::encode(k.verifying_key().as_bytes()).into_string()
}

/// Solana's compact-u16 length prefix.
fn compact_len(n: usize, out: &mut Vec<u8>) {
    let mut n = n as u16;
    loop {
        let mut b = (n & 0x7f) as u8;
        n >>= 7;
        if n != 0 {
            b |= 0x80;
        }
        out.push(b);
        if n == 0 {
            break;
        }
    }
}

fn decode32(s: &str) -> Result<[u8; 32]> {
    bs58::decode(s)
        .into_vec()?
        .try_into()
        .map_err(|_| anyhow!("{s} is not 32 bytes"))
}

/// The legacy message for one memo instruction, paid and signed by `payer`.
/// The payer is listed as a signer of the memo, so the memo is attributable.
pub fn memo_message(payer: &[u8; 32], blockhash: &[u8; 32], memo: &str) -> Result<Vec<u8>> {
    let program = decode32(MEMO_PROGRAM)?;
    let mut m = vec![1u8, 0, 1]; // 1 signature, 0 read-only signed, 1 read-only unsigned
    compact_len(2, &mut m);
    m.extend_from_slice(payer);
    m.extend_from_slice(&program);
    m.extend_from_slice(blockhash);
    compact_len(1, &mut m); // one instruction
    m.push(1); // program id index
    compact_len(1, &mut m); // accounts: the payer, as signer
    m.push(0);
    compact_len(memo.len(), &mut m);
    m.extend_from_slice(memo.as_bytes());
    Ok(m)
}

pub fn signed_tx(k: &SigningKey, message: &[u8]) -> (String, Vec<u8>) {
    let sig = k.sign(message).to_bytes();
    let mut tx = Vec::with_capacity(1 + 64 + message.len());
    compact_len(1, &mut tx);
    tx.extend_from_slice(&sig);
    tx.extend_from_slice(message);
    (bs58::encode(sig).into_string(), tx)
}

impl Rpc {
    pub fn new(url: &str) -> Result<Self> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent(concat!("weekend-wall-street/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            url: url.to_string(),
            http,
        })
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let resp: Value = self
            .http
            .post(&self.url)
            .json(&body)
            .send()
            .await
            .with_context(|| format!("{method}: request failed"))?
            .error_for_status()
            .with_context(|| format!("{method}: HTTP error"))?
            .json()
            .await?;
        if let Some(e) = resp.get("error") {
            bail!("{method}: {e}");
        }
        Ok(resp["result"].clone())
    }

    /// mainnet-beta, devnet or testnet, from the genesis hash.
    pub async fn cluster(&self) -> Result<&'static str> {
        let g = self.call("getGenesisHash", json!([])).await?;
        Ok(match g.as_str().unwrap_or_default() {
            MAINNET_GENESIS => "mainnet-beta",
            DEVNET_GENESIS => "devnet",
            TESTNET_GENESIS => "testnet",
            other => bail!("unknown cluster (genesis {other})"),
        })
    }

    pub async fn balance(&self, pubkey: &str) -> Result<u64> {
        let r = self
            .call("getBalance", json!([pubkey, {"commitment": "confirmed"}]))
            .await?;
        r["value"].as_u64().context("getBalance: no value")
    }

    /// Sends a memo and waits until it is confirmed. Returns the signature.
    pub async fn send_memo(&self, k: &SigningKey, memo: &str) -> Result<String> {
        let bh = self
            .call("getLatestBlockhash", json!([{"commitment": "confirmed"}]))
            .await?;
        let bh = decode32(bh["value"]["blockhash"].as_str().context("no blockhash")?)?;
        let msg = memo_message(k.verifying_key().as_bytes(), &bh, memo)?;
        let (sig, tx) = signed_tx(k, &msg);
        let b64 = base64::engine::general_purpose::STANDARD.encode(tx);
        let sent = self
            .call(
                "sendTransaction",
                json!([b64, {"encoding": "base64", "preflightCommitment": "confirmed"}]),
            )
            .await?;
        if sent.as_str() != Some(sig.as_str()) {
            bail!("sendTransaction returned {sent}, expected {sig}");
        }
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let st = self
                .call(
                    "getSignatureStatuses",
                    json!([[sig], {"searchTransactionHistory": false}]),
                )
                .await?;
            let s = &st["value"][0];
            if s.is_null() {
                continue;
            }
            if !s["err"].is_null() {
                bail!("memo transaction {sig} failed: {}", s["err"]);
            }
            if matches!(
                s["confirmationStatus"].as_str(),
                Some("confirmed" | "finalized")
            ) {
                return Ok(sig);
            }
        }
        bail!("memo transaction {sig} not confirmed after 120 s")
    }

    /// The memo texts in a confirmed transaction, and its signers.
    pub async fn read_memos(&self, signature: &str) -> Result<(Vec<String>, Vec<String>)> {
        let tx = self
            .call(
                "getTransaction",
                json!([signature, {"encoding": "jsonParsed", "commitment": "confirmed",
                                   "maxSupportedTransactionVersion": 0}]),
            )
            .await?;
        if tx.is_null() {
            bail!("transaction {signature} not found on this cluster");
        }
        let msg = &tx["transaction"]["message"];
        let memos = msg["instructions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|i| i["programId"].as_str() == Some(MEMO_PROGRAM))
            .filter_map(|i| i["parsed"].as_str().map(str::to_string))
            .collect();
        let signers = msg["accountKeys"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["signer"].as_bool() == Some(true))
            .filter_map(|a| a["pubkey"].as_str().map(str::to_string))
            .collect();
        Ok((memos, signers))
    }
}

pub fn explorer_url(signature: &str, cluster: &str) -> String {
    match cluster {
        "mainnet-beta" => format!("https://explorer.solana.com/tx/{signature}"),
        c => format!("https://explorer.solana.com/tx/{signature}?cluster={c}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_lengths() {
        let enc = |n| {
            let mut v = Vec::new();
            compact_len(n, &mut v);
            v
        };
        assert_eq!(enc(0), vec![0]);
        assert_eq!(enc(127), vec![0x7f]);
        assert_eq!(enc(128), vec![0x80, 0x01]);
        assert_eq!(enc(16383), vec![0xff, 0x7f]);
    }

    #[test]
    fn memo_tx_layout_and_signature() {
        let k = SigningKey::from_bytes(&[7u8; 32]);
        let mut kp = Vec::from(k.to_bytes());
        kp.extend_from_slice(k.verifying_key().as_bytes());
        let json = serde_json::to_string(&kp).unwrap();
        let k2 = keypair_from_json(&json).unwrap();
        assert_eq!(pubkey(&k), pubkey(&k2));

        let msg = memo_message(k.verifying_key().as_bytes(), &[9u8; 32], "hello").unwrap();
        // header 3 + keys 1+64 + blockhash 32 + ix count 1 + prog 1 + accts 2 + data 1+5
        assert_eq!(msg.len(), 3 + 65 + 32 + 1 + 1 + 2 + 6);
        assert_eq!(&msg[..4], &[1, 0, 1, 2]);
        assert!(msg.ends_with(b"hello"));
        let (sig, tx) = signed_tx(&k, &msg);
        assert_eq!(tx[0], 1);
        assert_eq!(&tx[65..], &msg[..]);
        let raw: [u8; 64] = bs58::decode(sig).into_vec().unwrap().try_into().unwrap();
        use ed25519_dalek::Verifier;
        k.verifying_key()
            .verify(&msg, &ed25519_dalek::Signature::from_bytes(&raw))
            .unwrap();
    }
}
