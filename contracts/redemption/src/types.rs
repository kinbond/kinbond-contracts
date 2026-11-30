use soroban_sdk::{contracterror, contracttype, Address};

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Terms {
    /// The bond's Stellar Asset Contract. This contract must be its admin.
    pub bond: Address,
    /// What principal is repaid in (normally the USDC SAC).
    pub payout: Address,
    /// Unix seconds. Holders may redeem from here on.
    pub maturity: u64,
    /// Unix seconds, >= maturity. From here the admin may claw back what's left.
    pub force_after: u64,
    /// Payout per bond unit is face_num / face_den (1/1 is par; 101/100 a 1% premium).
    pub face_num: i128,
    pub face_den: i128,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DataKey {
    Admin,
    PendingAdmin,
    Compliance,
    Terms,
    /// Payout held in escrow for force-redeemed holders, not yet claimed.
    TotalOwed,
    /// Bond units redeemed or clawed back so far.
    TotalRetired,
    Owed(Address),
    Retired(Address),
    Hold(Address),
}

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Error {
    InvalidTerms = 1,
    InvalidAmount = 2,
    NotMatured = 3,
    TooEarly = 4,
    OnHold = 5,
    NothingToRedeem = 6,
    NothingOwed = 7,
    Underfunded = 8,
    Overflow = 9,
    NoPendingAdmin = 10,
    NotBondAdmin = 11,
}
