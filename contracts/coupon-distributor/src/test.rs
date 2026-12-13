extern crate std;

use crate::{merkle, CouponDistributor, CouponDistributorClient, Error};
use soroban_sdk::{
    testutils::{storage::Persistent as _, Address as _, Deployer as _, Events as _, Ledger as _},
    token::{StellarAssetClient, TokenClient},
    vec, Address, BytesN, Env, String, Vec,
};

/// Same construction as the TypeScript builder in kinbond-backend:
/// pair neighbours left to right, carry an odd last node up unchanged.
pub fn tree(env: &Env, leaves: &[BytesN<32>]) -> std::vec::Vec<std::vec::Vec<BytesN<32>>> {
    let mut layers = std::vec![leaves.to_vec()];
    while layers.last().unwrap().len() > 1 {
        let prev = layers.last().unwrap();
        let mut next = std::vec::Vec::new();
        for pair in prev.chunks(2) {
            if pair.len() == 2 {
                next.push(merkle::node(env, &pair[0], &pair[1]));
            } else {
                next.push(pair[0].clone());
            }
        }
        layers.push(next);
    }
    layers
}

pub fn proof(env: &Env, layers: &[std::vec::Vec<BytesN<32>>], mut index: usize) -> Vec<BytesN<32>> {
    let mut out = Vec::new(env);
    for layer in &layers[..layers.len() - 1] {
        let sibling = index ^ 1;
        if sibling < layer.len() {
            out.push_back(layer[sibling].clone());
        }
        index /= 2;
    }
    out
}

struct Setup<'a> {
    env: Env,
    admin: Address,
    compliance: Address,
    usdc: TokenClient<'a>,
    dist: CouponDistributorClient<'a>,
    holders: std::vec::Vec<(Address, i128)>,
}

impl<'a> Setup<'a> {
    fn new(n: usize) -> Self {
        let env = Env::default();
        env.mock_all_auths();
        env.ledger().set_sequence_number(1_000);
        env.ledger().set_timestamp(1_700_000_000);

        let admin = Address::generate(&env);
        let compliance = Address::generate(&env);
        let usdc_issuer = Address::generate(&env);
        let usdc_sac = env.register_stellar_asset_contract_v2(usdc_issuer);
        let usdc = TokenClient::new(&env, &usdc_sac.address());
        StellarAssetClient::new(&env, &usdc_sac.address()).mint(&admin, &(1_000_000 * 10_000_000));

        let id = env.register(
            CouponDistributor,
            (admin.clone(), compliance.clone(), usdc_sac.address()),
        );
        let dist = CouponDistributorClient::new(&env, &id);
        let holders = (0..n)
            .map(|i| (Address::generate(&env), 100 * 10_000_000 * (i as i128 + 1)))
            .collect();
        Setup {
            env,
            admin,
            compliance,
            usdc,
            dist,
            holders,
        }
    }

    fn leaves(&self, period: u32) -> std::vec::Vec<BytesN<32>> {
        self.holders
            .iter()
            .map(|(h, a)| merkle::leaf(&self.env, &self.dist.address, period, h, *a))
            .collect()
    }

    fn total(&self) -> i128 {
        self.holders.iter().map(|(_, a)| a).sum()
    }

    /// Opens `period` over the current holders; returns the tree layers.
    fn open(&self, period: u32) -> std::vec::Vec<std::vec::Vec<BytesN<32>>> {
        let layers = tree(&self.env, &self.leaves(period));
        let root = layers.last().unwrap()[0].clone();
        self.dist.open_period(
            &period,
            &root,
            &self.total(),
            &999,
            &(1_700_000_000 + 30 * 86_400),
        );
        layers
    }
}

#[test]
fn every_holder_claims_exactly_their_coupon() {
    for n in [1usize, 2, 3, 5, 8, 13] {
        let s = Setup::new(n);
        let layers = s.open(1);
        assert_eq!(s.usdc.balance(&s.dist.address), s.total());
        for (i, (h, a)) in s.holders.iter().enumerate() {
            s.dist.claim(&1, h, a, &proof(&s.env, &layers, i));
            assert_eq!(s.usdc.balance(h), *a);
            assert!(s.dist.is_claimed(&1, h));
        }
        assert_eq!(s.usdc.balance(&s.dist.address), 0);
        assert_eq!(s.dist.period(&1).claimed, s.total());
    }
}

#[test]
fn a_second_claim_is_refused() {
    let s = Setup::new(4);
    let layers = s.open(1);
    let (h, a) = &s.holders[2];
    let p = proof(&s.env, &layers, 2);
    s.dist.claim(&1, h, a, &p);
    assert_eq!(
        s.dist.try_claim(&1, h, a, &p),
        Err(Ok(Error::AlreadyClaimed))
    );
}

#[test]
fn a_wrong_amount_holder_or_period_fails_the_proof() {
    let s = Setup::new(4);
    let layers = s.open(1);
    let (h, a) = &s.holders[1];
    let p = proof(&s.env, &layers, 1);
    assert_eq!(
        s.dist.try_claim(&1, h, &(a + 1), &p),
        Err(Ok(Error::InvalidProof))
    );
    let (other, _) = &s.holders[0];
    assert_eq!(
        s.dist.try_claim(&1, other, a, &p),
        Err(Ok(Error::InvalidProof))
    );
    let stranger = Address::generate(&s.env);
    assert_eq!(
        s.dist.try_claim(&1, &stranger, a, &p),
        Err(Ok(Error::InvalidProof))
    );
}

#[test]
fn a_leaf_from_one_period_cannot_be_claimed_in_another() {
    let s = Setup::new(3);
    let l1 = s.open(1);
    let l2 = s.open(2);
    let (h, a) = &s.holders[0];
    // period-1 proof presented against period 2
    assert_eq!(
        s.dist.try_claim(&2, h, a, &proof(&s.env, &l1, 0)),
        Err(Ok(Error::InvalidProof))
    );
    s.dist.claim(&2, h, a, &proof(&s.env, &l2, 0));
    s.dist.claim(&1, h, a, &proof(&s.env, &l1, 0));
    assert_eq!(s.usdc.balance(h), 2 * a);
}

#[test]
fn a_proof_built_for_another_deployment_is_useless_here() {
    let s = Setup::new(3);
    let layers = s.open(1);
    // A second distributor with the same holders and amounts.
    let other = s.env.register(
        CouponDistributor,
        (
            s.admin.clone(),
            s.compliance.clone(),
            s.usdc.address.clone(),
        ),
    );
    let other = CouponDistributorClient::new(&s.env, &other);
    // Root and proof from the first deployment.
    let root = layers.last().unwrap()[0].clone();
    other.open_period(&1, &root, &s.total(), &999, &(1_700_000_000 + 86_400));
    let (h, a) = &s.holders[0];
    assert_eq!(
        other.try_claim(&1, h, a, &proof(&s.env, &layers, 0)),
        Err(Ok(Error::InvalidProof))
    );
}

#[test]
fn held_holders_cannot_claim_until_released() {
    let s = Setup::new(3);
    let layers = s.open(1);
    let (h, a) = &s.holders[1];
    let p = proof(&s.env, &layers, 1);
    s.dist.hold(h, &1);
    assert_eq!(s.dist.hold_reason(h), Some(1));
    assert_eq!(s.dist.try_claim(&1, h, a, &p), Err(Ok(Error::OnHold)));
    s.dist.release(h);
    assert_eq!(s.dist.hold_reason(h), None);
    s.dist.claim(&1, h, a, &p);
    assert_eq!(s.usdc.balance(h), *a);
}

#[test]
fn claims_close_at_the_deadline_and_the_rest_is_swept_once() {
    let s = Setup::new(4);
    let layers = s.open(1);
    let deadline = s.dist.period(&1).deadline;

    let (h0, a0) = &s.holders[0];
    s.dist.claim(&1, h0, a0, &proof(&s.env, &layers, 0));
    // h1 is held through the deadline; h2, h3 just never claim.
    s.dist.hold(&s.holders[1].0, &7);

    assert_eq!(s.dist.try_sweep(&1), Err(Ok(Error::ClaimWindowOpen)));

    s.env.ledger().set_timestamp(deadline); // last valid second
    let (h2, a2) = &s.holders[2];
    s.dist.claim(&1, h2, a2, &proof(&s.env, &layers, 2));

    s.env.ledger().set_timestamp(deadline + 1);
    let (h3, a3) = &s.holders[3];
    assert_eq!(
        s.dist.try_claim(&1, h3, a3, &proof(&s.env, &layers, 3)),
        Err(Ok(Error::ClaimWindowClosed))
    );

    let before = s.usdc.balance(&s.admin);
    let swept = s.dist.sweep(&1);
    assert_eq!(swept, s.holders[1].1 + a3);
    assert_eq!(s.usdc.balance(&s.admin), before + swept);
    assert_eq!(s.usdc.balance(&s.dist.address), 0);
    assert_eq!(s.dist.try_sweep(&1), Err(Ok(Error::AlreadySwept)));
}

#[test]
fn a_root_that_overstates_the_total_cannot_pay_more_than_was_funded() {
    let s = Setup::new(3);
    let leaves = s.leaves(1);
    let layers = tree(&s.env, &leaves);
    let root = layers.last().unwrap()[0].clone();
    // Fund only the first two coupons.
    let short = s.holders[0].1 + s.holders[1].1;
    s.dist
        .open_period(&1, &root, &short, &999, &(1_700_000_000 + 86_400));
    for i in 0..2 {
        let (h, a) = &s.holders[i];
        s.dist.claim(&1, h, a, &proof(&s.env, &layers, i));
    }
    let (h, a) = &s.holders[2];
    assert_eq!(
        s.dist.try_claim(&1, h, a, &proof(&s.env, &layers, 2)),
        Err(Ok(Error::OverClaim))
    );
}

#[test]
fn period_parameters_are_validated() {
    let s = Setup::new(2);
    let root = BytesN::from_array(&s.env, &[9; 32]);
    let dl = 1_700_000_000 + 86_400;
    assert_eq!(
        s.dist.try_open_period(&1, &root, &0, &999, &dl),
        Err(Ok(Error::InvalidAmount))
    );
    // snapshot must come from a ledger that has already closed
    assert_eq!(
        s.dist.try_open_period(&1, &root, &10, &1_000, &dl),
        Err(Ok(Error::InvalidRecordLedger))
    );
    assert_eq!(
        s.dist.try_open_period(&1, &root, &10, &999, &1_700_000_000),
        Err(Ok(Error::InvalidDeadline))
    );
    s.dist.open_period(&5, &root, &10, &999, &dl);
    assert_eq!(
        s.dist.try_open_period(&5, &root, &10, &999, &dl),
        Err(Ok(Error::PeriodNotIncreasing))
    );
    assert_eq!(
        s.dist.try_open_period(&4, &root, &10, &999, &dl),
        Err(Ok(Error::PeriodNotIncreasing))
    );
    assert_eq!(s.dist.last_period(), Some(5));
    assert_eq!(s.dist.try_period(&4), Err(Ok(Error::UnknownPeriod)));
}

#[test]
fn bad_claim_inputs_are_rejected_before_hashing() {
    let s = Setup::new(2);
    let layers = s.open(1);
    let (h, _) = &s.holders[0];
    assert_eq!(
        s.dist.try_claim(&1, h, &0, &proof(&s.env, &layers, 0)),
        Err(Ok(Error::InvalidAmount))
    );
    let mut long = Vec::new(&s.env);
    for _ in 0..=merkle::MAX_PROOF_LEN {
        long.push_back(BytesN::from_array(&s.env, &[1; 32]));
    }
    assert_eq!(
        s.dist.try_claim(&1, h, &s.holders[0].1, &long),
        Err(Ok(Error::ProofTooLong))
    );
    assert_eq!(
        s.dist.try_claim(&9, h, &1, &vec![&s.env]),
        Err(Ok(Error::UnknownPeriod))
    );
}

#[test]
fn only_the_roles_can_do_role_things() {
    let env = Env::default();
    let admin = Address::generate(&env);
    let compliance = Address::generate(&env);
    let usdc = env.register_stellar_asset_contract_v2(Address::generate(&env));
    let id = env.register(
        CouponDistributor,
        (admin.clone(), compliance.clone(), usdc.address()),
    );
    let d = CouponDistributorClient::new(&env, &id);
    let h = Address::generate(&env);
    // No auths mocked: every privileged call must fail.
    assert!(d.try_hold(&h, &1).is_err());
    assert!(d.try_release(&h).is_err());
    assert!(d.try_set_compliance(&h).is_err());
    assert!(d.try_propose_admin(&h).is_err());
    assert!(d
        .try_open_period(&1, &BytesN::from_array(&env, &[0; 32]), &1, &0, &1)
        .is_err());
    assert!(d.try_sweep(&1).is_err());
}

#[test]
fn admin_handover_needs_the_new_admin_to_accept() {
    let s = Setup::new(1);
    let next = Address::generate(&s.env);
    assert_eq!(s.dist.try_accept_admin(), Err(Ok(Error::NoPendingAdmin)));
    s.dist.propose_admin(&next);
    assert_eq!(s.dist.admin(), s.admin);
    s.dist.accept_admin();
    // env.auths() only covers the last top-level call, so read it first.
    let auths = s.env.auths();
    assert_eq!(auths.len(), 1);
    assert_eq!(auths[0].0, next);
    assert_eq!(s.dist.admin(), next);
}

/// Ledgers in `days` at 5-second closes.
fn days(days: u32) -> u32 {
    days * 17_280
}

/// Moves the ledger `d` days forward, sequence and time together.
fn advance(env: &Env, d: u32) {
    env.ledger().with_mut(|l| {
        l.sequence_number += days(d);
        l.timestamp += d as u64 * 86_400;
    });
}

fn period_ttl(s: &Setup, period: u32) -> u32 {
    s.env.as_contract(&s.dist.address, || {
        s.env
            .storage()
            .persistent()
            .get_ttl(&crate::DataKey::Period(period))
    })
}

#[test]
fn a_period_with_a_distant_deadline_stays_live_until_then() {
    let s = Setup::new(3);
    let layers = tree(&s.env, &s.leaves(1));
    let root = layers.last().unwrap()[0].clone();
    let deadline = 1_700_000_000 + 90 * 86_400;
    s.dist.open_period(&1, &root, &s.total(), &999, &deadline);
    let instance_ttl = || s.env.deployer().get_contract_instance_ttl(&s.dist.address);

    // Entries used to live ~30 days from their last write.
    assert!(period_ttl(&s, 1) >= days(90));
    assert!(instance_ttl() >= days(90));

    // Nobody claims for 80 days: the period and the contract are still live
    // with the rest of the window to go, and a claim goes through.
    advance(&s.env, 80);
    assert!(period_ttl(&s, 1) >= days(10));
    assert!(instance_ttl() >= days(10));
    let (h, a) = &s.holders[2];
    s.dist.claim(&1, h, a, &proof(&s.env, &layers, 2));
    assert_eq!(s.usdc.balance(h), *a);
    let marker_ttl = s.env.as_contract(&s.dist.address, || {
        s.env
            .storage()
            .persistent()
            .get_ttl(&crate::DataKey::Claimed(1, h.clone()))
    });
    assert!(
        marker_ttl >= days(10),
        "the claimed marker outlives the window"
    );
}

#[test]
fn anyone_can_extend_a_period_and_unknown_periods_are_ignored() {
    let s = Setup::new(2);
    s.open(1);

    // Past the deadline, unswept: extending keeps it around to be swept.
    advance(&s.env, 31);
    let before = period_ttl(&s, 1);
    s.dist.extend_period(&1);
    assert!(s.env.auths().is_empty(), "no signature needed");
    assert!(period_ttl(&s, 1) > before);
    assert!(period_ttl(&s, 1) >= 518_400);

    s.dist.extend_period(&42);
    assert!(s.env.auths().is_empty());

    s.dist.sweep(&1);
    let swept = period_ttl(&s, 1);
    advance(&s.env, 1);
    s.dist.extend_period(&1);
    assert_eq!(
        period_ttl(&s, 1),
        swept - days(1),
        "a swept period is left to expire"
    );
}

#[test]
fn claims_emit_an_event() {
    let s = Setup::new(2);
    let layers = s.open(1);
    let (h, a) = &s.holders[0];
    s.dist.claim(&1, h, a, &proof(&s.env, &layers, 0));
    let ev = s.env.events().all();
    let last = ev.events().last().unwrap().clone();
    // contract id is our distributor
    match &last.body {
        soroban_sdk::xdr::ContractEventBody::V0(b) => assert_eq!(b.topics.len(), 3),
    }
}

/// Fixed vector shared with kinbond-backend's `merkle.test.ts`. If either
/// side's encoding drifts, one of the two tests fails.
#[test]
fn leaf_encoding_matches_the_shared_test_vector() {
    let env = Env::default();
    let contract = Address::from_string(&String::from_str(
        &env,
        "CBIELTK6YBZJU5UP2WWQEUCYKLPU6AUNZ2BQ4WWFEIE3USCIHMXQDAMA",
    ));
    let holder = Address::from_string(&String::from_str(
        &env,
        "GAAZI4TCR3TY5OJHCTJC2A4QSY6CJWJH5IAJTGKIN2ER7LBNVKOCCWN7",
    ));
    let l = merkle::leaf(&env, &contract, 3, &holder, 1_250 * 10_000_000);
    let hex: std::string::String = l
        .to_array()
        .iter()
        .map(|b| std::format!("{b:02x}"))
        .collect();
    std::println!("leaf {hex}");
    let l2 = merkle::leaf(&env, &contract, 3, &holder, 1);
    let n = merkle::node(&env, &l, &l2);
    let hex2: std::string::String = n
        .to_array()
        .iter()
        .map(|b| std::format!("{b:02x}"))
        .collect();
    std::println!("node {hex2}");
    assert_eq!(hex, LEAF_VECTOR);
    assert_eq!(hex2, NODE_VECTOR);
}

const LEAF_VECTOR: &str = "d2f76931de91a860a3088667252d5f5b20fe448db1db39d84fb7efb0fa7f8de5";
const NODE_VECTOR: &str = "7db020a6022210a6202f3ee6330f02069f12fcfb358b24be72554469a4819a2b";
