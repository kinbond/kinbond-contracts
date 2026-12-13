//! Principal repayment for a SEP-8 regulated bond.
//!
//! Holders' trustlines rest in `AUTHORIZED_TO_MAINTAIN_LIABILITIES`, so nobody can move the
//! bond on their own: not by a classic payment, and not through the Stellar Asset Contract
//! (SAC). This contract is made the bond SAC's **admin**, which lets it run the same
//! authorize -> act -> re-lock sequence the SEP-8 approval server builds, inside one call:
//!
//! - `redeem(holder)`, signed by the holder after maturity: authorize the trustline, burn
//!   the whole balance, return the trustline to rest, pay face value. All or nothing.
//! - `force_redeem(holder)`, by the admin after the grace period: claw the balance back and
//!   put the face value in escrow, which the holder (or anyone for them) claims later. This
//!   covers holders who are unreachable, have lost keys, or never act.
//!
//! The SAC's `set_authorized(false)` on a classic trustline sets
//! AUTHORIZED_TO_MAINTAIN_LIABILITIES rather than freezing it (soroban-env-host,
//! `set_trustline_authorization`), so a redeemed holder is left exactly at rest.
//!
//! Escrowed payouts are reserved: `redeem` and `withdraw` can only use funds above what is
//! owed. The admin can hand the SAC admin role back with `release_bond_admin`.
#![no_std]

mod events;
mod types;

#[cfg(test)]
mod test;

use soroban_sdk::{contract, contractimpl, panic_with_error, token, Address, Env};

pub use types::{DataKey, Error, Terms};

const TTL_EXTEND_TO: u32 = 518_400;
const TTL_THRESHOLD: u32 = 120_960;

#[contract]
pub struct Redemption;

#[contractimpl]
impl Redemption {
    #[allow(clippy::too_many_arguments)]
    pub fn __constructor(
        env: Env,
        admin: Address,
        compliance: Address,
        bond: Address,
        payout: Address,
        maturity: u64,
        force_after: u64,
        face_num: i128,
        face_den: i128,
    ) {
        if force_after < maturity || face_num <= 0 || face_den <= 0 {
            panic_with_error!(&env, Error::InvalidTerms);
        }
        let s = env.storage().instance();
        s.set(&DataKey::Admin, &admin);
        s.set(&DataKey::Compliance, &compliance);
        s.set(
            &DataKey::Terms,
            &Terms {
                bond,
                payout,
                maturity,
                force_after,
                face_num,
                face_den,
            },
        );
        s.set(&DataKey::TotalOwed, &0i128);
        s.set(&DataKey::TotalRetired, &0i128);
        s.extend_ttl(TTL_THRESHOLD, TTL_EXTEND_TO);
    }

    /// Move principal into the contract. Anyone may top up on the admin's behalf only with
    /// the admin's authorization.
    pub fn fund(env: Env, amount: i128) -> Result<(), Error> {
        let admin = Self::admin(env.clone());
        admin.require_auth();
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        let t = Self::terms(env.clone());
        token::Client::new(&env, &t.payout).transfer(
            &admin,
            env.current_contract_address(),
            &amount,
        );
        Self::bump(&env);
        events::Funded { amount }.publish(&env);
        Ok(())
    }

    /// The holder redeems their whole balance at face value. Returns the payout.
    pub fn redeem(env: Env, holder: Address) -> Result<i128, Error> {
        holder.require_auth();
        let t = Self::terms(env.clone());
        if env.ledger().timestamp() < t.maturity {
            return Err(Error::NotMatured);
        }
        if Self::hold_reason(env.clone(), holder.clone()).is_some() {
            return Err(Error::OnHold);
        }
        let sac = token::StellarAssetClient::new(&env, &t.bond);
        Self::require_bond_admin(&env, &sac)?;
        let balance = token::Client::new(&env, &t.bond).balance(&holder);
        if balance <= 0 {
            return Err(Error::NothingToRedeem);
        }
        let payout = Self::face(&t, balance)?;
        if payout > Self::available(env.clone()) {
            return Err(Error::Underfunded);
        }

        // The SEP-8 sandwich, in Soroban: open the trustline, burn, put it back to rest.
        sac.set_authorized(&holder, &true);
        token::Client::new(&env, &t.bond).burn(&holder, &balance);
        sac.set_authorized(&holder, &false);

        token::Client::new(&env, &t.payout).transfer(
            &env.current_contract_address(),
            &holder,
            &payout,
        );
        Self::add_retired(&env, &holder, balance);
        events::Redeemed {
            holder,
            bond_amount: balance,
            payout,
        }
        .publish(&env);
        Ok(payout)
    }

    /// After the grace period the admin claws back a holder's remaining bond and puts its
    /// face value in escrow for them. Works on held holders too; their claim waits for release.
    pub fn force_redeem(env: Env, holder: Address) -> Result<i128, Error> {
        Self::admin(env.clone()).require_auth();
        let t = Self::terms(env.clone());
        if env.ledger().timestamp() < t.force_after {
            return Err(Error::TooEarly);
        }
        let sac = token::StellarAssetClient::new(&env, &t.bond);
        Self::require_bond_admin(&env, &sac)?;
        let balance = token::Client::new(&env, &t.bond).balance(&holder);
        if balance <= 0 {
            return Err(Error::NothingToRedeem);
        }
        let owed = Self::face(&t, balance)?;
        if owed > Self::available(env.clone()) {
            return Err(Error::Underfunded);
        }

        sac.clawback(&holder, &balance);

        let key = DataKey::Owed(holder.clone());
        let prev: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        env.storage().persistent().set(&key, &(prev + owed));
        let total: i128 = env
            .storage()
            .instance()
            .get(&DataKey::TotalOwed)
            .unwrap_or(0);
        env.storage()
            .instance()
            .set(&DataKey::TotalOwed, &(total + owed));
        Self::add_retired(&env, &holder, balance);
        // The holder was force-redeemed because they weren't around, so the escrow may
        // wait a long time: keep it, and the instance it's paid from, live as long as the
        // network allows.
        Self::keep_escrow(&env, &key);
        events::ForceRedeemed {
            holder,
            bond_amount: balance,
            owed,
        }
        .publish(&env);
        Ok(owed)
    }

    /// Pay out a force-redeemed holder's escrow. Anyone may submit; it only pays the holder.
    pub fn claim(env: Env, holder: Address) -> Result<i128, Error> {
        if Self::hold_reason(env.clone(), holder.clone()).is_some() {
            return Err(Error::OnHold);
        }
        let key = DataKey::Owed(holder.clone());
        let owed: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        if owed <= 0 {
            return Err(Error::NothingOwed);
        }
        env.storage().persistent().remove(&key);
        let total: i128 = env
            .storage()
            .instance()
            .get(&DataKey::TotalOwed)
            .unwrap_or(0);
        env.storage()
            .instance()
            .set(&DataKey::TotalOwed, &(total - owed));
        Self::bump(&env);
        let t = Self::terms(env.clone());
        token::Client::new(&env, &t.payout).transfer(
            &env.current_contract_address(),
            &holder,
            &owed,
        );
        events::OwedClaimed {
            holder,
            amount: owed,
        }
        .publish(&env);
        Ok(owed)
    }

    /// Keep `holder`'s escrow, and the contract instance, live for the network's maximum
    /// TTL. Anyone may call this: it only pays rent. Does nothing if there's no escrow.
    ///
    /// `force_redeem` already extends that far; a keeper calls this periodically for every
    /// holder still owed, so an unclaimed escrow is never archived. See `docs/DESIGN.md`.
    pub fn extend_owed(env: Env, holder: Address) {
        let key = DataKey::Owed(holder);
        if env.storage().persistent().has(&key) {
            Self::keep_escrow(&env, &key);
        }
    }

    /// After the grace period the admin may take back funds beyond what is owed in escrow.
    pub fn withdraw(env: Env, amount: i128) -> Result<(), Error> {
        let admin = Self::admin(env.clone());
        admin.require_auth();
        let t = Self::terms(env.clone());
        if env.ledger().timestamp() < t.force_after {
            return Err(Error::TooEarly);
        }
        if amount <= 0 || amount > Self::available(env.clone()) {
            return Err(Error::InvalidAmount);
        }
        token::Client::new(&env, &t.payout).transfer(
            &env.current_contract_address(),
            &admin,
            &amount,
        );
        Self::bump(&env);
        events::Withdrawn { amount }.publish(&env);
        Ok(())
    }

    /// Hand the bond SAC's admin role to `new_admin` (normally back to the issuer).
    pub fn release_bond_admin(env: Env, new_admin: Address) -> Result<(), Error> {
        Self::admin(env.clone()).require_auth();
        let t = Self::terms(env.clone());
        let sac = token::StellarAssetClient::new(&env, &t.bond);
        Self::require_bond_admin(&env, &sac)?;
        sac.set_admin(&new_admin);
        events::BondAdminReleased { new_admin }.publish(&env);
        Ok(())
    }

    // ----- compliance and roles ---------------------------------------------

    pub fn hold(env: Env, holder: Address, reason: u32) {
        Self::compliance(env.clone()).require_auth();
        Self::put_persistent(&env, &DataKey::Hold(holder.clone()), &reason);
        events::Held { holder, reason }.publish(&env);
    }

    pub fn release(env: Env, holder: Address) {
        Self::compliance(env.clone()).require_auth();
        env.storage()
            .persistent()
            .remove(&DataKey::Hold(holder.clone()));
        Self::bump(&env);
        events::Released { holder }.publish(&env);
    }

    pub fn set_compliance(env: Env, compliance: Address) {
        Self::admin(env.clone()).require_auth();
        env.storage()
            .instance()
            .set(&DataKey::Compliance, &compliance);
        Self::bump(&env);
    }

    pub fn propose_admin(env: Env, new_admin: Address) {
        Self::admin(env.clone()).require_auth();
        env.storage()
            .instance()
            .set(&DataKey::PendingAdmin, &new_admin);
        Self::bump(&env);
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
        Self::bump(&env);
        events::AdminChanged { admin: pending }.publish(&env);
        Ok(())
    }

    // ----- reads ------------------------------------------------------------

    pub fn admin(env: Env) -> Address {
        env.storage().instance().get(&DataKey::Admin).unwrap()
    }

    pub fn compliance(env: Env) -> Address {
        env.storage().instance().get(&DataKey::Compliance).unwrap()
    }

    pub fn terms(env: Env) -> Terms {
        env.storage().instance().get(&DataKey::Terms).unwrap()
    }

    /// Whether this contract is the bond SAC's admin, i.e. ready to redeem.
    pub fn ready(env: Env) -> bool {
        let t = Self::terms(env.clone());
        token::StellarAssetClient::new(&env, &t.bond).admin() == env.current_contract_address()
    }

    /// What `amount` bond units pay at face value.
    pub fn quote(env: Env, amount: i128) -> Result<i128, Error> {
        Self::face(&Self::terms(env), amount)
    }

    /// Principal in the contract not reserved for escrowed holders.
    pub fn available(env: Env) -> i128 {
        let t = Self::terms(env.clone());
        let held = token::Client::new(&env, &t.payout).balance(&env.current_contract_address());
        held - Self::total_owed(env)
    }

    pub fn total_owed(env: Env) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey::TotalOwed)
            .unwrap_or(0)
    }

    pub fn total_retired(env: Env) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey::TotalRetired)
            .unwrap_or(0)
    }

    pub fn owed(env: Env, holder: Address) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey::Owed(holder))
            .unwrap_or(0)
    }

    pub fn retired(env: Env, holder: Address) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey::Retired(holder))
            .unwrap_or(0)
    }

    pub fn hold_reason(env: Env, holder: Address) -> Option<u32> {
        env.storage().persistent().get(&DataKey::Hold(holder))
    }
}

impl Redemption {
    fn face(t: &Terms, amount: i128) -> Result<i128, Error> {
        if amount < 0 {
            return Err(Error::InvalidAmount);
        }
        amount
            .checked_mul(t.face_num)
            .map(|v| v / t.face_den)
            .ok_or(Error::Overflow)
    }

    fn require_bond_admin(env: &Env, sac: &token::StellarAssetClient) -> Result<(), Error> {
        if sac.admin() != env.current_contract_address() {
            return Err(Error::NotBondAdmin);
        }
        Ok(())
    }

    fn add_retired(env: &Env, holder: &Address, amount: i128) {
        let key = DataKey::Retired(holder.clone());
        let prev: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        Self::put_persistent(env, &key, &(prev + amount));
        let total: i128 = env
            .storage()
            .instance()
            .get(&DataKey::TotalRetired)
            .unwrap_or(0);
        env.storage()
            .instance()
            .set(&DataKey::TotalRetired, &(total + amount));
        Self::bump(env);
    }

    fn put_persistent<V: soroban_sdk::IntoVal<Env, soroban_sdk::Val>>(
        env: &Env,
        key: &DataKey,
        v: &V,
    ) {
        env.storage().persistent().set(key, v);
        env.storage()
            .persistent()
            .extend_ttl(key, TTL_THRESHOLD, TTL_EXTEND_TO);
        Self::bump(env);
    }

    fn keep_escrow(env: &Env, key: &DataKey) {
        let max = env.storage().max_ttl();
        env.storage().persistent().extend_ttl(key, max, max);
        env.storage().instance().extend_ttl(max, max);
    }

    fn bump(env: &Env) {
        env.storage()
            .instance()
            .extend_ttl(TTL_THRESHOLD, TTL_EXTEND_TO);
    }
}
