//! Merkle tree encoding shared with the off-chain snapshot builder.
//!
//! leaf = sha256(0x00 || xdr(ScVal::Vec[contract, period: u32, holder, amount: i128]))
//! node = sha256(0x01 || min(a, b) || max(a, b))
//!
//! The 0x00/0x01 prefixes keep a 64-byte internal node from ever being read
//! as a leaf. Sorting each pair means a proof is just the list of siblings,
//! with no left/right bits. The contract address is inside the leaf so a proof
//! for one deployment is useless against another.
use soroban_sdk::{xdr::ToXdr, Address, Bytes, BytesN, Env, Vec};

/// 2^32 leaves is far more holders than any bond will have.
pub const MAX_PROOF_LEN: u32 = 32;

pub fn leaf(
    env: &Env,
    contract: &Address,
    period: u32,
    holder: &Address,
    amount: i128,
) -> BytesN<32> {
    let mut buf = Bytes::from_array(env, &[0u8]);
    buf.append(&(contract.clone(), period, holder.clone(), amount).to_xdr(env));
    env.crypto().sha256(&buf).to_bytes()
}

pub fn node(env: &Env, a: &BytesN<32>, b: &BytesN<32>) -> BytesN<32> {
    let (lo, hi) = if a.to_array() <= b.to_array() {
        (a, b)
    } else {
        (b, a)
    };
    let mut buf = Bytes::from_array(env, &[1u8]);
    buf.append(&Bytes::from(lo.clone()));
    buf.append(&Bytes::from(hi.clone()));
    env.crypto().sha256(&buf).to_bytes()
}

pub fn verify(env: &Env, leaf: BytesN<32>, proof: &Vec<BytesN<32>>, root: &BytesN<32>) -> bool {
    let mut acc = leaf;
    for sibling in proof.iter() {
        acc = node(env, &acc, &sibling);
    }
    acc == *root
}
