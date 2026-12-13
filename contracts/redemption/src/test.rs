extern crate std;

use crate::{Error, Redemption, RedemptionClient};
use soroban_sdk::{
    testutils::{storage::Persistent as _, Address as _, Deployer as _, IssuerFlags, Ledger as _},
    token::{StellarAssetClient, TokenClient},
    Address, Env,
};

const MATURITY: u64 = 1_900_000_000;
const FORCE_AFTER: u64 = MATURITY + 90 * 86_400;
const UNIT: i128 = 10_000_000;

struct Setup<'a> {
    env: Env,
    admin: Address,
    bond: TokenClient<'a>,
    bond_sac: StellarAssetClient<'a>,
    usdc: TokenClient<'a>,
    r: RedemptionClient<'a>,
    alice: Address,
    bob: Address,
}

/// A regulated bond (AUTH_REQUIRED | REVOCABLE | CLAWBACK), two holders at rest with 750 and
/// 650 units, a redemption contract made the bond's SAC admin and funded with `fund` USDC.
fn setup<'a>(fund: i128, face: (i128, i128)) -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(MATURITY - 1000);

    let issuer = Address::generate(&env);
    let admin = Address::generate(&env);
    let bond_contract = env.register_stellar_asset_contract_v2(issuer.clone());
    for f in [
        IssuerFlags::RequiredFlag,
        IssuerFlags::RevocableFlag,
        IssuerFlags::ClawbackEnabledFlag,
    ] {
        bond_contract.issuer().set_flag(f);
    }
    let bond_sac = StellarAssetClient::new(&env, &bond_contract.address());
    let bond = TokenClient::new(&env, &bond_contract.address());
    let usdc_contract = env.register_stellar_asset_contract_v2(Address::generate(&env));
    let usdc = TokenClient::new(&env, &usdc_contract.address());
    StellarAssetClient::new(&env, &usdc.address).mint(&admin, &(1_000_000 * UNIT));

    let alice = Address::generate(&env);
    let bob = Address::generate(&env);
    for (h, n) in [(&alice, 750), (&bob, 650)] {
        bond_sac.set_authorized(h, &true);
        bond_sac.mint(h, &(n * UNIT));
        // At rest: holding, unable to move it alone.
        bond_sac.set_authorized(h, &false);
    }

    let id = env.register(
        Redemption,
        (
            admin.clone(),
            admin.clone(),
            bond.address.clone(),
            usdc.address.clone(),
            MATURITY,
            FORCE_AFTER,
            face.0,
            face.1,
        ),
    );
    let r = RedemptionClient::new(&env, &id);
    bond_sac.set_admin(&id);
    if fund > 0 {
        r.fund(&fund);
    }
    Setup {
        env,
        admin,
        bond,
        bond_sac,
        usdc,
        r,
        alice,
        bob,
    }
}

fn mature(s: &Setup) {
    s.env.ledger().set_timestamp(MATURITY);
}

#[test]
fn a_holder_cannot_move_the_bond_alone_but_can_redeem_at_maturity() {
    let s = setup(1_400 * UNIT, (1, 1));
    // At rest the SAC refuses a plain transfer (the reason redemption needs the admin role).
    assert!(s.bond.try_transfer(&s.alice, &s.bob, &1).is_err());
    assert!(s.r.ready());

    assert_eq!(s.r.try_redeem(&s.alice), Err(Ok(Error::NotMatured)));
    mature(&s);
    assert_eq!(s.r.redeem(&s.alice), 750 * UNIT);

    assert_eq!(s.bond.balance(&s.alice), 0);
    assert_eq!(s.usdc.balance(&s.alice), 750 * UNIT);
    // Left at rest again, never left authorized.
    assert!(!s.bond_sac.authorized(&s.alice));
    assert_eq!(s.r.retired(&s.alice), 750 * UNIT);
    assert_eq!(s.r.total_retired(), 750 * UNIT);
    assert_eq!(s.r.try_redeem(&s.alice), Err(Ok(Error::NothingToRedeem)));
}

#[test]
fn a_premium_is_paid_and_rounded_down() {
    let s = setup(2_000 * UNIT, (101, 100));
    mature(&s);
    assert_eq!(s.r.quote(&3), 3); // 3.03 stroops -> 3
    assert_eq!(s.r.redeem(&s.bob), 6_565_000_000); // 650 * 1.01 = 656.5 units
}

#[test]
fn underfunding_refuses_before_anything_is_burned() {
    let s = setup(700 * UNIT, (1, 1));
    mature(&s);
    assert_eq!(s.r.try_redeem(&s.alice), Err(Ok(Error::Underfunded)));
    assert_eq!(s.bond.balance(&s.alice), 750 * UNIT);
    assert!(!s.bond_sac.authorized(&s.alice));
    s.r.fund(&(50 * UNIT));
    s.r.redeem(&s.alice);
}

#[test]
fn a_held_holder_cannot_redeem_until_released() {
    let s = setup(1_400 * UNIT, (1, 1));
    mature(&s);
    s.r.hold(&s.alice, &1);
    assert_eq!(s.r.try_redeem(&s.alice), Err(Ok(Error::OnHold)));
    s.r.release(&s.alice);
    s.r.redeem(&s.alice);
}

#[test]
fn stragglers_are_clawed_back_into_reserved_escrow() {
    let s = setup(1_400 * UNIT, (1, 1));
    mature(&s);
    s.r.redeem(&s.alice);
    // Bob never acts.
    assert_eq!(s.r.try_force_redeem(&s.bob), Err(Ok(Error::TooEarly)));
    s.env.ledger().set_timestamp(FORCE_AFTER);
    assert_eq!(s.r.force_redeem(&s.bob), 650 * UNIT);
    assert_eq!(s.bond.balance(&s.bob), 0);
    assert_eq!(s.r.owed(&s.bob), 650 * UNIT);
    assert_eq!(s.r.total_owed(), 650 * UNIT);
    // Bob's money is reserved: none of it is available for anything else.
    assert_eq!(s.r.available(), 0);
    assert_eq!(s.r.try_withdraw(&1), Err(Ok(Error::InvalidAmount)));

    // Anyone can push the claim; it only pays Bob.
    assert_eq!(s.r.claim(&s.bob), 650 * UNIT);
    assert_eq!(s.usdc.balance(&s.bob), 650 * UNIT);
    assert_eq!(s.r.total_owed(), 0);
    assert_eq!(s.r.try_claim(&s.bob), Err(Ok(Error::NothingOwed)));
    assert_eq!(s.r.total_retired(), 1_400 * UNIT);
}

#[test]
fn a_held_straggler_is_still_clawed_back_but_paid_only_after_release() {
    let s = setup(1_400 * UNIT, (1, 1));
    s.r.hold(&s.bob, &7);
    s.env.ledger().set_timestamp(FORCE_AFTER);
    s.r.force_redeem(&s.bob);
    assert_eq!(s.r.try_claim(&s.bob), Err(Ok(Error::OnHold)));
    s.r.release(&s.bob);
    s.r.claim(&s.bob);
}

#[test]
fn escrow_reserved_for_one_holder_cannot_fund_another() {
    // Enough for Bob's escrow but not also for Alice.
    let s = setup(1_000 * UNIT, (1, 1));
    s.env.ledger().set_timestamp(FORCE_AFTER);
    s.r.force_redeem(&s.bob);
    assert_eq!(s.r.available(), 350 * UNIT);
    assert_eq!(s.r.try_redeem(&s.alice), Err(Ok(Error::Underfunded)));
}

#[test]
fn the_admin_withdraws_only_surplus_and_only_after_the_grace_period() {
    let s = setup(2_000 * UNIT, (1, 1));
    mature(&s);
    s.r.redeem(&s.alice);
    assert_eq!(s.r.try_withdraw(&(100 * UNIT)), Err(Ok(Error::TooEarly)));
    s.env.ledger().set_timestamp(FORCE_AFTER);
    s.r.force_redeem(&s.bob);
    // 2000 - 750 paid - 650 reserved = 600 surplus
    assert_eq!(
        s.r.try_withdraw(&(601 * UNIT)),
        Err(Ok(Error::InvalidAmount))
    );
    let before = s.usdc.balance(&s.admin);
    s.r.withdraw(&(600 * UNIT));
    assert_eq!(s.usdc.balance(&s.admin), before + 600 * UNIT);
    s.r.claim(&s.bob);
}

#[test]
fn nothing_happens_unless_the_contract_is_the_bond_admin() {
    let s = setup(1_400 * UNIT, (1, 1));
    mature(&s);
    let issuer_again = Address::generate(&s.env);
    s.r.release_bond_admin(&issuer_again);
    assert_eq!(s.bond_sac.admin(), issuer_again);
    assert!(!s.r.ready());
    assert_eq!(s.r.try_redeem(&s.alice), Err(Ok(Error::NotBondAdmin)));
    s.env.ledger().set_timestamp(FORCE_AFTER);
    assert_eq!(s.r.try_force_redeem(&s.bob), Err(Ok(Error::NotBondAdmin)));
    assert_eq!(s.bond.balance(&s.alice), 750 * UNIT);
}

#[test]
fn redeeming_needs_the_holders_own_signature() {
    let s = setup(1_400 * UNIT, (1, 1));
    mature(&s);
    s.env.set_auths(&[]); // no mocked auth from here on
    assert!(s.r.try_redeem(&s.alice).is_err());
    assert!(s.r.try_force_redeem(&s.bob).is_err());
    assert!(s.r.try_withdraw(&1).is_err());
    assert!(s.r.try_hold(&s.alice, &1).is_err());
    assert_eq!(s.bond.balance(&s.alice), 750 * UNIT);
}

#[test]
fn bad_terms_are_refused_at_deploy() {
    let env = Env::default();
    let a = Address::generate(&env);
    for (m, f, n, d) in [(10u64, 9u64, 1i128, 1i128), (10, 10, 0, 1), (10, 10, 1, 0)] {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            env.register(
                Redemption,
                (a.clone(), a.clone(), a.clone(), a.clone(), m, f, n, d),
            )
        }));
        assert!(r.is_err());
    }
}

/// Ledgers in `d` days at 5-second closes.
fn days(d: u32) -> u32 {
    d * 17_280
}

fn advance(env: &Env, d: u32) {
    env.ledger().with_mut(|l| {
        l.sequence_number += days(d);
        l.timestamp += d as u64 * 86_400;
    });
}

fn owed_ttl(s: &Setup, holder: &Address) -> u32 {
    s.env.as_contract(&s.r.address, || {
        s.env
            .storage()
            .persistent()
            .get_ttl(&crate::DataKey::Owed(holder.clone()))
    })
}

#[test]
fn an_escrow_outlives_the_old_30_day_ttl() {
    let s = setup(1_400 * UNIT, (1, 1));
    s.env.ledger().set_timestamp(FORCE_AFTER);
    s.r.force_redeem(&s.bob);
    let instance_ttl = || s.env.deployer().get_contract_instance_ttl(&s.r.address);
    assert_eq!(owed_ttl(&s, &s.bob), s.env.storage().max_ttl());
    assert_eq!(instance_ttl(), s.env.storage().max_ttl());

    // Bob turns up 200 days later; entries used to last ~30 days untouched.
    advance(&s.env, 200);
    assert!(owed_ttl(&s, &s.bob) > days(100));
    assert!(instance_ttl() > days(100));
    assert_eq!(s.r.claim(&s.bob), 650 * UNIT);
    assert_eq!(s.usdc.balance(&s.bob), 650 * UNIT);
}

#[test]
fn anyone_can_extend_an_escrow_and_it_is_a_no_op_without_one() {
    let s = setup(1_400 * UNIT, (1, 1));
    s.env.ledger().set_timestamp(FORCE_AFTER);
    s.r.force_redeem(&s.bob);
    advance(&s.env, 100);
    assert!(owed_ttl(&s, &s.bob) < s.env.storage().max_ttl());

    s.r.extend_owed(&s.bob);
    assert!(s.env.auths().is_empty(), "no signature needed");
    assert_eq!(owed_ttl(&s, &s.bob), s.env.storage().max_ttl());

    // Alice has no escrow: nothing is written, nothing is owed.
    s.r.extend_owed(&s.alice);
    assert!(s.env.auths().is_empty());
    assert_eq!(s.r.owed(&s.alice), 0);
    let alice_has_entry = s.env.as_contract(&s.r.address, || {
        s.env
            .storage()
            .persistent()
            .has(&crate::DataKey::Owed(s.alice.clone()))
    });
    assert!(!alice_has_entry);
}
