use soroban_sdk::{contracterror, contracttype, Address, BytesN};

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DataKey {
    Admin,
    PendingAdmin,
    Compliance,
    Payout,
    LastPeriod,
    Period(u32),
    Claimed(u32, Address),
    Hold(Address),
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Period {
    /// Merkle root over every (contract, period, holder, amount) leaf.
    pub root: BytesN<32>,
    /// Sum of all leaves; funded into the contract when the period opens.
    pub total: i128,
    /// Paid out so far. Never exceeds `total`.
    pub claimed: i128,
    /// Ledger the register snapshot was read at.
    pub record_ledger: u32,
    /// Last ledger timestamp (unix seconds) at which a claim is accepted.
    pub deadline: u64,
    pub swept: bool,
}

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Error {
    PeriodNotIncreasing = 1,
    InvalidAmount = 2,
    InvalidRecordLedger = 3,
    InvalidDeadline = 4,
    UnknownPeriod = 5,
    ClaimWindowClosed = 6,
    ClaimWindowOpen = 7,
    OnHold = 8,
    AlreadyClaimed = 9,
    ProofTooLong = 10,
    InvalidProof = 11,
    OverClaim = 12,
    AlreadySwept = 13,
    NoPendingAdmin = 14,
}
