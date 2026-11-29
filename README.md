<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/kinbond/.github/main/profile/kinbond-wordmark-dark.png">
    <img alt="Kinbond" src="https://raw.githubusercontent.com/kinbond/.github/main/profile/kinbond-wordmark-light.png" width="260">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/kinbond/kinbond-contracts/actions/workflows/ci.yml"><img src="https://github.com/kinbond/kinbond-contracts/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue" alt="License: Apache-2.0"></a>
  <img src="https://img.shields.io/badge/Soroban-SDK%2029-0F766E" alt="Soroban SDK 29">
  <img src="https://img.shields.io/badge/Stellar-testnet-7D00FF" alt="Stellar testnet">
</p>

# kinbond-contracts

Soroban contracts for **Kinbond**, a reference stack for diaspora bonds on
Stellar. These are bonds a country, city or cooperative sells to its
emigrants. Israel has sold them since 1951, India in 1998 and 2000, and
Nigeria sold a $300M diaspora bond in 2017. They are hard to run because
the issuer has to know, for every holder and every transfer, that the
holder is eligible. They also have to pay coupons to whoever held the bond
on the record date.

Stellar already has the transfer half: a classic asset with
`AUTH_REQUIRED | AUTH_REVOCABLE | AUTH_CLAWBACK_ENABLED`, and a
[SEP-8](https://github.com/stellar/stellar-protocol/blob/master/ecosystem/sep-0008.md)
approval server co-signing every transfer. That server is
[kinbond-backend](https://github.com/kinbond/kinbond-backend). This repo
adds the half that needs a contract: **paying coupons to the holders on a
closed register.**

> Testnet reference implementation. Not an offer of securities, not audited.

## How a coupon is paid

```
 approval server            snapshot tool                 coupon-distributor (Soroban)
 ───────────────            ─────────────                 ────────────────────────────
 closes the register   ──►  reads every trustline   ──►   open_period(period, root, total,
 before the record          from Horizon, drops            record_ledger, deadline)
 date: every transfer       frozen / unapproved /          funds `total` from the admin
 is refused                 inventory accounts,
                            builds a Merkle tree           claim(period, holder, amount, proof)
                                                           pays the holder; anyone may submit

                                                           sweep(period) after the deadline
```

Why it is built this way, including what was tested to justify each
choice: **[docs/DESIGN.md](docs/DESIGN.md)**.

## Contract interface

| Function | Who | What |
|---|---|---|
| `__constructor(admin, compliance, payout)` | deployer | `payout` is the coupon token's contract (e.g. the USDC SAC) |
| `open_period(period, root, total, record_ledger, deadline)` | admin | commit the period's tree and fund it; periods strictly increase |
| `claim(period, holder, amount, proof)` | anyone | pays `amount` to `holder` if the proof checks out |
| `sweep(period)` | admin | after the deadline, return what was not claimed |
| `hold(holder, reason)` / `release(holder)` | compliance | block / unblock a holder's claims |
| `set_compliance`, `propose_admin`, `accept_admin` | admin / pending admin | role changes; admin handover is two-step |
| `period`, `last_period`, `is_claimed`, `hold_reason`, `leaf` | anyone | reads; `leaf` lets tree builders check their encoding |

Every state change emits an event (`period_opened`, `claimed`, `swept`,
`held`, `released`, ...). The keys an indexer filters on (period, holder)
are carried as topics.

## Tests

```
cargo test                 # 18 tests
stellar contract build     # target/wasm32v1-none/release/kinbond_coupon_distributor.wasm
```

- `src/test.rs` covers claims across tree sizes 1 to 13, double claims,
  wrong amount, holder or period, proofs replayed against another
  deployment, holds, the deadline boundary second, sweeping once, an
  over-stated root capped at the funded total, parameter validation, role
  checks, and two-step admin handover. It also pins the leaf and node
  encoding with a test vector shared with kinbond-backend.
- `src/sac_behaviour.rs` pins how the Stellar Asset Contract treats an
  `AUTH_REQUIRED` asset held by contracts, because the design depends on it.

## On testnet

The full flow was run on testnet end to end: issue, three SEP-8 approved
transfers, the refusals, closing the register, the snapshot, the coupon
period and two pushed claims. The record, with every account, contract id
and transaction hash, is in kinbond-backend's
[`docs/testnet-run.json`](https://github.com/kinbond/kinbond-backend/blob/main/docs/testnet-run.json).

| | |
|---|---|
| Coupon distributor | [`CDK4U3FY5HYTQIPHIA3NOR6UWLJDZALIQMM4MJJ7NOU2FCMQNCWBYO7H`](https://stellar.expert/explorer/testnet/contract/CDK4U3FY5HYTQIPHIA3NOR6UWLJDZALIQMM4MJJ7NOU2FCMQNCWBYO7H) |
| Bond SAC (`KINB27`) | [`CDPIU22MXKL7YKDAV6P6MMDUIP7SQNB2DJ34EOLVTQ5WEWC3BBMNT4L3`](https://stellar.expert/explorer/testnet/contract/CDPIU22MXKL7YKDAV6P6MMDUIP7SQNB2DJ34EOLVTQ5WEWC3BBMNT4L3) |
| Payout SAC (`KUSD`, a demo stablecoin) | [`CCMQXESXOV6YIF36MUKBCVRNOEFHOMJXWB5B5UXX52E7R3QYNMIRUVZK`](https://stellar.expert/explorer/testnet/contract/CCMQXESXOV6YIF36MUKBCVRNOEFHOMJXWB5B5UXX52E7R3QYNMIRUVZK) |
| Deployed wasm sha256 | `fd707f8b1f69be4efd4aec323d895ccf89ff94d126ee1029a4250c2e18a4448b`, identical to `stellar contract build` of this repo (checked with `stellar contract fetch`) |

Coupon period 1 paid 3% (half of a 6% annual coupon): 22.50 KUSD to the
holder of 750 bonds and 19.50 KUSD to the holder of 650, pushed by the
distributor ([open](https://stellar.expert/explorer/testnet/tx/5ef67bc1731c132cdeb379ea837f6a484504fae081d74f7cc178b223873f6e41), [claim 1](https://stellar.expert/explorer/testnet/tx/a9d3fbd32f1975f0419493216166705693d5988dad6fa55e02362adac272830a), [claim 2](https://stellar.expert/explorer/testnet/tx/b36218816aabf428655387b3f39769cb3624ee4356ac96a0628cf990b1e21cb7)). A repeated claim failed with
`#9 AlreadyClaimed`.

## License

Apache-2.0
