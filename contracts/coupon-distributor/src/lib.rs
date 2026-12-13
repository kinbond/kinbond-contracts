//! Coupon distributor for a SEP-8 regulated bond.
//!
//! The bond itself is a classic Stellar asset with `AUTH_REQUIRED`,
//! `AUTH_REVOCABLE` and `AUTH_CLAWBACK_ENABLED` set, and every transfer goes
//! through the issuer's SEP-8 approval server. That server also closes the
//! register for a window before each coupon date, so the balances read during
//! the window are the record-date balances.
//!
//! The issuer takes that snapshot off-chain, computes each holder's coupon,
//! and commits one Merkle root per period here, funding the full amount in the
//! same call. Holders (or anyone on their behalf) then claim with a proof. The
//! payout always goes to the holder named in the leaf.
//!
//! A compliance role can put a holder on hold (sanctions hit, court order,
//! clawback in progress). A held holder cannot claim; whatever is unclaimed at
//! the deadline is swept back to the admin.
//!
//! What this contract deliberately does *not* do is check the holder's bond
//! trustline. Under the SEP-8 "sandwich" pattern every holder rests in
//! `AUTHORIZED_TO_MAINTAIN_LIABILITIES`, and the Stellar Asset Contract's
//! `authorized()` reports `false` for that state, so it cannot tell a resting
//! holder from a frozen one. Eligibility is decided when the snapshot is
//! built and, after that, by the hold list. See `docs/DESIGN.md`.
#![no_std]

mod events;
pub mod merkle;
mod types;

#[cfg(test)]
mod sac_behaviour;
#[cfg(test)]
mod test;

use soroban_sdk::{contract, contractimpl, token, Address, BytesN, Env, Vec};

pub use types::{DataKey, Error, Period};

/// Roughly 30 days at 5s ledgers. Every write extends to at least this.
const TTL_EXTEND_TO: u32 = 518_400;
/// Extend once fewer than ~7 days remain.
const TTL_THRESHOLD: u32 = 120_960;
/// Used to turn a claim deadline into a ledger count. Stellar closes a ledger
/// about every 5 seconds; the `TTL_EXTEND_TO` margin added on top absorbs
/// moderately faster closes.
const SECS_PER_LEDGER: u64 = 5;

#[contract]
pub struct CouponDistributor;

#[contractimpl]
impl CouponDistributor {
    /// `payout` is the token coupons are paid in (normally the USDC SAC).
    pub fn __constructor(env: Env, admin: Address, compliance: Address, payout: Address) {
        let s = env.storage().instance();
        s.set(&DataKey::Admin, &admin);
        s.set(&DataKey::Compliance, &compliance);
        s.set(&DataKey::Payout, &payout);
        s.extend_ttl(TTL_THRESHOLD, TTL_EXTEND_TO);
    }

    // ----- periods ---------------------------------------------------------

    /// Commit the coupon tree for `period` and fund it in one step.
    ///
    /// `total` must equal the sum of every leaf in the tree; the contract
    /// cannot check that, but it refuses to pay out more than `total`, so a
    /// wrong root can under-pay holders and never drain another period.
    /// Periods must strictly increase. `record_ledger` is the ledger the
    /// snapshot was read at and must already have closed.
    pub fn open_period(
        env: Env,
        period: u32,
        root: BytesN<32>,
        total: i128,
        record_ledger: u32,
        deadline: u64,
    ) -> Result<(), Error> {
        let admin = Self::admin(env.clone());
        admin.require_auth();

        if let Some(last) = env.storage().instance().get::<_, u32>(&DataKey::LastPeriod) {
            if period <= last {
                return Err(Error::PeriodNotIncreasing);
            }
        }
        if total <= 0 {
            return Err(Error::InvalidAmount);
        }
        if record_ledger >= env.ledger().sequence() {
            return Err(Error::InvalidRecordLedger);
        }
        if deadline <= env.ledger().timestamp() {
            return Err(Error::InvalidDeadline);
        }

        token::Client::new(&env, &Self::payout(env.clone())).transfer(
            &admin,
            env.current_contract_address(),
            &total,
        );

        let p = Period {
            root: root.clone(),
            total,
            claimed: 0,
            record_ledger,
            deadline,
            swept: false,
        };
        Self::put_period(&env, period, &p);
        env.storage().instance().set(&DataKey::LastPeriod, &period);
        Self::bump_instance_through(&env, deadline);

        events::PeriodOpened {
            period,
            root,
            total,
            record_ledger,
            deadline,
        }
        .publish(&env);
        Ok(())
    }

    /// Pay `holder` its coupon for `period`.
    ///
    /// Anyone may submit the claim, because the money can only go to the
    /// holder in the leaf. That lets the issuer push coupons to holders whose
    /// wallets never call contracts.
    pub fn claim(
        env: Env,
        period: u32,
        holder: Address,
        amount: i128,
        proof: Vec<BytesN<32>>,
    ) -> Result<(), Error> {
        let mut p = Self::get_period(&env, period)?;
        if env.ledger().timestamp() > p.deadline || p.swept {
            return Err(Error::ClaimWindowClosed);
        }
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        if Self::hold_reason(env.clone(), holder.clone()).is_some() {
            return Err(Error::OnHold);
        }
        let claimed_key = DataKey::Claimed(period, holder.clone());
        if env.storage().persistent().has(&claimed_key) {
            return Err(Error::AlreadyClaimed);
        }
        if proof.len() > merkle::MAX_PROOF_LEN {
            return Err(Error::ProofTooLong);
        }
        let leaf = merkle::leaf(
            &env,
            &env.current_contract_address(),
            period,
            &holder,
            amount,
        );
        if !merkle::verify(&env, leaf, &proof, &p.root) {
            return Err(Error::InvalidProof);
        }
        let claimed = p.claimed.checked_add(amount).ok_or(Error::OverClaim)?;
        if claimed > p.total {
            return Err(Error::OverClaim);
        }

        p.claimed = claimed;
        Self::put_period(&env, period, &p);
        // The marker only has to outlive the claim window: once it closes no
        // claim for this period is accepted, marker or not.
        let ttl = Self::ttl_through(&env, p.deadline);
        env.storage().persistent().set(&claimed_key, &true);
        env.storage()
            .persistent()
            .extend_ttl(&claimed_key, ttl, ttl);
        Self::bump_instance_through(&env, p.deadline);

        token::Client::new(&env, &Self::payout(env.clone())).transfer(
            &env.current_contract_address(),
            &holder,
            &amount,
        );

        events::Claimed {
            period,
            holder,
            amount,
        }
        .publish(&env);
        Ok(())
    }

    /// After the deadline, return whatever was not claimed (including the
    /// coupons of held holders) to the admin. A period can be swept once.
    pub fn sweep(env: Env, period: u32) -> Result<i128, Error> {
        let admin = Self::admin(env.clone());
        admin.require_auth();

        let mut p = Self::get_period(&env, period)?;
        if p.swept {
            return Err(Error::AlreadySwept);
        }
        if env.ledger().timestamp() <= p.deadline {
            return Err(Error::ClaimWindowOpen);
        }
        let remaining = p.total - p.claimed;
        p.swept = true;
        Self::put_period(&env, period, &p);
        Self::bump_instance(&env);

        if remaining > 0 {
            token::Client::new(&env, &Self::payout(env.clone())).transfer(
                &env.current_contract_address(),
                &admin,
                &remaining,
            );
        }
        events::Swept {
            period,
            amount: remaining,
        }
        .publish(&env);
        Ok(remaining)
    }

    /// Keep an open period's storage, and the contract instance, live
    /// through its claim deadline. Anyone may call this: it only pays rent.
    ///
    /// `open_period` and every claim already extend that far, capped at the
    /// network's maximum TTL. A keeper only needs to call this when a
    /// deadline is further out than that maximum, or to keep an unswept
    /// period live after its deadline. Unknown and swept periods are left
    /// alone.
    pub fn extend_period(env: Env, period: u32) {
        let Ok(p) = Self::get_period(&env, period) else {
            return;
        };
        if p.swept {
            return;
        }
        let ttl = Self::ttl_through(&env, p.deadline);
        env.storage()
            .persistent()
            .extend_ttl(&DataKey::Period(period), ttl, ttl);
        Self::bump_instance_through(&env, p.deadline);
    }

    // ----- compliance ------------------------------------------------------

    /// Stop `holder` from claiming any period until released. `reason` is an
    /// issuer-defined code (for example 1 = sanctions screening hit).
    pub fn hold(env: Env, holder: Address, reason: u32) {
        Self::compliance(env.clone()).require_auth();
        let key = DataKey::Hold(holder.clone());
        env.storage().persistent().set(&key, &reason);
        env.storage()
            .persistent()
            .extend_ttl(&key, TTL_THRESHOLD, TTL_EXTEND_TO);
        Self::bump_instance(&env);
        events::Held { holder, reason }.publish(&env);
    }

    pub fn release(env: Env, holder: Address) {
        Self::compliance(env.clone()).require_auth();
        env.storage()
            .persistent()
            .remove(&DataKey::Hold(holder.clone()));
        Self::bump_instance(&env);
        events::Released { holder }.publish(&env);
    }

    // ----- roles -----------------------------------------------------------

    pub fn set_compliance(env: Env, compliance: Address) {
        Self::admin(env.clone()).require_auth();
        env.storage()
            .instance()
            .set(&DataKey::Compliance, &compliance);
        Self::bump_instance(&env);
        events::ComplianceSet { compliance }.publish(&env);
    }

    /// Two-step admin handover: the new admin must accept, so a typo cannot
    /// strand the funds of open periods.
    pub fn propose_admin(env: Env, new_admin: Address) {
        Self::admin(env.clone()).require_auth();
        env.storage()
            .instance()
            .set(&DataKey::PendingAdmin, &new_admin);
        Self::bump_instance(&env);
        events::AdminProposed { admin: new_admin }.publish(&env);
    }

    pub fn accept_admin(env: Env) -> Result<(), Error> {
        let pending: Address = env
            .storage()
            .instance()
            .get(&DataKey::PendingAdmin)
            .ok_or(Error::NoPendingAdmin)?;
        pending.require_auth();
        env.storage().instance().set(&DataKey::Admin, &pending);
        env.storage().instance().remove(&DataKey::PendingAdmin);
        Self::bump_instance(&env);
        events::AdminChanged { admin: pending }.publish(&env);
        Ok(())
    }

    // ----- reads -----------------------------------------------------------

    pub fn admin(env: Env) -> Address {
        env.storage().instance().get(&DataKey::Admin).unwrap()
    }

    pub fn compliance(env: Env) -> Address {
        env.storage().instance().get(&DataKey::Compliance).unwrap()
    }

    pub fn payout(env: Env) -> Address {
        env.storage().instance().get(&DataKey::Payout).unwrap()
    }

    pub fn period(env: Env, period: u32) -> Result<Period, Error> {
        Self::get_period(&env, period)
    }

    pub fn last_period(env: Env) -> Option<u32> {
        env.storage().instance().get(&DataKey::LastPeriod)
    }

    pub fn is_claimed(env: Env, period: u32, holder: Address) -> bool {
        env.storage()
            .persistent()
            .has(&DataKey::Claimed(period, holder))
    }

    pub fn hold_reason(env: Env, holder: Address) -> Option<u32> {
        env.storage().persistent().get(&DataKey::Hold(holder))
    }

    /// The leaf hash for a claim, so off-chain tree builders can check they
    /// encode leaves exactly as the contract does.
    pub fn leaf(env: Env, period: u32, holder: Address, amount: i128) -> BytesN<32> {
        merkle::leaf(
            &env,
            &env.current_contract_address(),
            period,
            &holder,
            amount,
        )
    }
}

impl CouponDistributor {
    fn get_period(env: &Env, period: u32) -> Result<Period, Error> {
        env.storage()
            .persistent()
            .get(&DataKey::Period(period))
            .ok_or(Error::UnknownPeriod)
    }

    /// Write a period and keep it live through its deadline.
    fn put_period(env: &Env, period: u32, p: &Period) {
        let key = DataKey::Period(period);
        let ttl = Self::ttl_through(env, p.deadline);
        env.storage().persistent().set(&key, p);
        env.storage().persistent().extend_ttl(&key, ttl, ttl);
    }

    /// Ledgers from now until `deadline`, plus `TTL_EXTEND_TO` of margin,
    /// capped at the network's maximum TTL. Never less than `TTL_EXTEND_TO`
    /// (unless the network maximum is lower), so a period past its deadline
    /// still lives long enough to be swept.
    fn ttl_through(env: &Env, deadline: u64) -> u32 {
        let secs = deadline.saturating_sub(env.ledger().timestamp());
        let ledgers = u32::try_from(secs / SECS_PER_LEDGER).unwrap_or(u32::MAX);
        ledgers
            .saturating_add(TTL_EXTEND_TO)
            .min(env.storage().max_ttl())
    }

    fn bump_instance_through(env: &Env, deadline: u64) {
        let ttl = Self::ttl_through(env, deadline);
        env.storage().instance().extend_ttl(ttl, ttl);
    }

    fn bump_instance(env: &Env) {
        env.storage()
            .instance()
            .extend_ttl(TTL_THRESHOLD, TTL_EXTEND_TO);
    }
}
