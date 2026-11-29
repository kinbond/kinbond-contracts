//! How the Stellar Asset Contract treats a regulated (AUTH_REQUIRED) bond
//! when Soroban contracts are involved. These are not tests of our code; they
//! pin down host behaviour our design relies on, so an SDK or protocol change
//! that alters it fails loudly here instead of silently in production.
//!
//! Trustline behaviour (classic G-accounts resting in
//! AUTHORIZED_TO_MAINTAIN_LIABILITIES) can't be set up in the test host, so
//! that half is shown against testnet by kinbond-backend's e2e script.
extern crate std;

use soroban_sdk::{
    testutils::{Address as _, IssuerFlags},
    token::{StellarAssetClient, TokenClient},
    Address, Env,
};

fn regulated_bond(env: &Env) -> (StellarAssetClient<'_>, TokenClient<'_>) {
    let issuer = Address::generate(env);
    let sac = env.register_stellar_asset_contract_v2(issuer);
    sac.issuer().set_flag(IssuerFlags::RequiredFlag);
    sac.issuer().set_flag(IssuerFlags::RevocableFlag);
    sac.issuer().set_flag(IssuerFlags::ClawbackEnabledFlag);
    (
        StellarAssetClient::new(env, &sac.address()),
        TokenClient::new(env, &sac.address()),
    )
}

#[test]
fn a_contract_cannot_receive_the_bond_until_the_issuer_authorizes_it() {
    let env = Env::default();
    env.mock_all_auths();
    let (admin, _) = regulated_bond(&env);
    let vault = Address::generate(&env); // a contract address

    // Under AUTH_REQUIRED a new contract balance starts deauthorized, so
    // the issuer cannot even mint into it...
    assert!(admin.try_mint(&vault, &10).is_err());
    assert!(!admin.authorized(&vault));

    // ...until it explicitly authorizes that contract.
    admin.set_authorized(&vault, &true);
    admin.mint(&vault, &10);
    assert!(admin.authorized(&vault));
}

#[test]
fn deauthorizing_a_contract_balance_freezes_it_in_both_directions() {
    let env = Env::default();
    env.mock_all_auths();
    let (admin, bond) = regulated_bond(&env);
    let a = Address::generate(&env);
    let b = Address::generate(&env);
    for x in [&a, &b] {
        admin.set_authorized(x, &true);
    }
    admin.mint(&a, &100);
    bond.transfer(&a, &b, &40);

    admin.set_authorized(&a, &false);
    assert!(bond.try_transfer(&a, &b, &1).is_err(), "frozen sender");
    assert!(bond.try_transfer(&b, &a, &1).is_err(), "frozen receiver");
    // Contract balances have no maintain-liabilities middle state: the
    // SAC only knows authorized or not.
    assert_eq!(bond.balance(&a), 60);
}

#[test]
fn the_issuer_can_claw_back_from_a_contract_balance() {
    let env = Env::default();
    env.mock_all_auths();
    let (admin, bond) = regulated_bond(&env);
    let vault = Address::generate(&env);
    admin.set_authorized(&vault, &true);
    admin.mint(&vault, &100);
    // Clawback works on a frozen balance too, which is the realistic case:
    // freeze first, then claw back under the court order.
    admin.set_authorized(&vault, &false);
    admin.clawback(&vault, &30);
    assert_eq!(bond.balance(&vault), 70);
}

#[test]
fn without_the_clawback_flag_at_creation_a_balance_cannot_be_clawed_back() {
    let env = Env::default();
    env.mock_all_auths();
    let issuer = Address::generate(&env);
    let sac = env.register_stellar_asset_contract_v2(issuer);
    sac.issuer().set_flag(IssuerFlags::RequiredFlag);
    let admin = StellarAssetClient::new(&env, &sac.address());
    let vault = Address::generate(&env);
    admin.set_authorized(&vault, &true);
    admin.mint(&vault, &100);
    // Setting the flag later does not reach balances created before it,
    // which is why the issue script sets all three flags before any
    // trustline exists.
    sac.issuer().set_flag(IssuerFlags::ClawbackEnabledFlag);
    assert!(admin.try_clawback(&vault, &1).is_err());
}
