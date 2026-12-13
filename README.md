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
adds the two halves that need contracts:

- **`coupon-distributor`** pays coupons to the holders on a closed register.
- **`redemption`** repays the principal at maturity. Holders redeem in one
  atomic call, and holders who never act are clawed back into escrow.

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
| `extend_period(period)` | anyone | keep a period's storage live through its deadline ([why](docs/DESIGN.md#keeping-periods-live-storage-ttl)) |
| `hold(holder, reason)` / `release(holder)` | compliance | block / unblock a holder's claims |
| `set_compliance`, `propose_admin`, `accept_admin` | admin / pending admin | role changes; admin handover is two-step |
| `period`, `last_period`, `is_claimed`, `hold_reason`, `leaf` | anyone | reads; `leaf` lets tree builders check their encoding |

Every state change emits an event (`period_opened`, `claimed`, `swept`,
`held`, `released`, ...). The keys an indexer filters on (period, holder)
are carried as topics.

## How the principal is repaid

A holder at rest can't move the bond: not with a classic payment, and not
through the Stellar Asset Contract (SAC). So the `redemption` contract is
made the bond SAC's **admin**. It then runs the same steps the SEP-8
approval server uses, inside one Soroban call:

```
redeem(holder), signed by the holder, after maturity:
  SAC.set_authorized(holder, true)    open the trustline
  SAC.burn(holder, whole balance)     retire the bond
  SAC.set_authorized(holder, false)   back to AUTHORIZED_TO_MAINTAIN_LIABILITIES
  payout.transfer(contract -> holder, balance * face_num / face_den)
```

All or nothing: an underfunded contract refuses before anything is burned.
`set_authorized(false)` on a classic trustline returns it to rest rather
than freezing it (soroban-env-host `set_trustline_authorization`), and the
testnet run below shows the flags afterwards.

Holders who never act, because they're unreachable, lost their keys or are
on compliance hold, are handled after a grace period:
`force_redeem(holder)` claws the balance back and puts its face value in
**escrow**. The escrow is reserved: no other redemption and no admin
withdrawal can spend it. `claim(holder)` pays it out later, and anyone may
submit the claim because it only pays the holder.

| Function | Who | What |
|---|---|---|
| `__constructor(admin, compliance, bond, payout, maturity, force_after, face_num, face_den)` | deployer | `face_num/face_den` is the payout per bond unit (1/1 is par) |
| `fund(amount)` | admin | move principal into the contract |
| `redeem(holder)` | holder | after `maturity`: burn the whole balance, pay face value |
| `force_redeem(holder)` | admin | after `force_after`: claw back, escrow the face value |
| `claim(holder)` | anyone | pay out a holder's escrow |
| `extend_owed(holder)` | anyone | keep a holder's escrow live; a keeper calls it until every escrow is claimed ([why](docs/DESIGN.md#keeping-escrow-live)) |
| `withdraw(amount)` | admin | after `force_after`, only funds above what's escrowed |
| `release_bond_admin(new_admin)` | admin | hand the SAC admin role back, normally to the issuer |
| `hold` / `release` | compliance | block a holder's redemption and escrow claim |
| `ready`, `terms`, `quote`, `available`, `owed`, `retired`, `total_owed`, `total_retired` | anyone | reads |

## Tests

```
cargo test                 # 33 tests: 20 coupon-distributor, 13 redemption
stellar contract build     # target/wasm32v1-none/release/kinbond_{coupon_distributor,redemption}.wasm
```

- `src/test.rs` covers claims across tree sizes 1 to 13, double claims,
  wrong amount, holder or period, proofs replayed against another
  deployment, holds, the deadline boundary second, sweeping once, an
  over-stated root capped at the funded total, parameter validation, role
  checks, and two-step admin handover. It also pins the leaf and node
  encoding with a test vector shared with kinbond-backend.
- `src/sac_behaviour.rs` pins how the Stellar Asset Contract treats an
  `AUTH_REQUIRED` asset held by contracts, because the design depends on it.
- `redemption/src/test.rs` covers:
  - redeeming before and at maturity, and the trustline left at rest
  - premiums rounded down
  - underfunding refused before anything is burned
  - holds
  - clawback timing, escrow reserved against other redemptions and against
    withdrawal, and pushed claims
  - surplus-only withdrawal
  - refusing to act once the SAC admin role is handed back
  - required signatures
  - invalid terms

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
| Deployed wasm sha256 | `fd707f8b1f69be4efd4aec323d895ccf89ff94d126ee1029a4250c2e18a4448b`, identical to `stellar contract build` at [`v0.1.0`](https://github.com/kinbond/kinbond-contracts/tree/v0.1.0) (checked with `stellar contract fetch`). It predates `extend_period`. |

Coupon period 1 paid 3% (half of a 6% annual coupon): 22.50 KUSD to the
holder of 750 bonds and 19.50 KUSD to the holder of 650, pushed by the
distributor ([open](https://stellar.expert/explorer/testnet/tx/5ef67bc1731c132cdeb379ea837f6a484504fae081d74f7cc178b223873f6e41), [claim 1](https://stellar.expert/explorer/testnet/tx/a9d3fbd32f1975f0419493216166705693d5988dad6fa55e02362adac272830a), [claim 2](https://stellar.expert/explorer/testnet/tx/b36218816aabf428655387b3f39769cb3624ee4356ac96a0628cf990b1e21cb7)). A repeated claim failed with
`#9 AlreadyClaimed`.

### Redemption on testnet

Run with a separate short-dated bond (`KINB26`) so the main demo bond is
left alone. The record is in kinbond-backend's
[`docs/redemption-run.json`](https://github.com/kinbond/kinbond-backend/blob/main/docs/redemption-run.json).

| Step | Result |
|---|---|
| Issuer hands the bond SAC admin to the [redemption contract](https://stellar.expert/explorer/testnet/contract/CDXRTRM3KOWUL5OJDQADTQGEOPV7QMRQBHLGC2XMC3DDMA3YRPWZYGJN) | [set_admin](https://stellar.expert/explorer/testnet/tx/07d74f55de0d776db205b49ec568f5e1eaf7afe8139cfa8c10236025b63ab657) |
| Alice redeems before maturity | refused, `#3 NotMatured` |
| Alice redeems at maturity: authorize, burn 750, back to rest, pay | [redeem](https://stellar.expert/explorer/testnet/tx/b29bc5e1e270e73ffbea741d0a1b142224eeb96a7afe23ea3cfef93bc9d2bdec), 750 KUSD |
| Alice's trustline afterwards, from Horizon | balance 0, `is_authorized: false`, `is_authorized_to_maintain_liabilities: true` (at rest, not frozen) |
| Admin claws Bob back before the grace period ends | refused, `#4 TooEarly` |
| After the grace period: Bob's 650 clawed back into escrow | [force_redeem](https://stellar.expert/explorer/testnet/tx/3bf22a6277076d74f6702e863097cc79593b7154cad35c9325ff0d959714b3b8) |
| Bob's escrow pushed to him | [claim](https://stellar.expert/explorer/testnet/tx/889aaa3356ad45cd830daa27e51baf04621900bde4fa83be754fe41e381ff1e6), 650 KUSD |
| Claiming again | refused, `#7 NothingOwed` |
| SAC admin handed back to the issuer | [release_bond_admin](https://stellar.expert/explorer/testnet/tx/b8406c4327198318dfef110b293beb986e45799fda5f33970e918ecd392b54a4); `ready()` is then `false` |

The deployed wasm's sha256 (`7a0baee7…`) matches `stellar contract build`
at commit [`a81d461`](https://github.com/kinbond/kinbond-contracts/commit/a81d461), before `extend_owed` was added.

## License

Apache-2.0
