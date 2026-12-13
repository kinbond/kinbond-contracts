# Design

Kinbond is a reference stack for a bond that only eligible investors can
hold, built from Stellar's own regulated-asset tools rather than a custom
token. This repo holds the one piece that has to be a contract: coupon
payment. Transfer control lives in
[kinbond-backend](https://github.com/kinbond/kinbond-backend).

## The bond is a classic asset, not a custom token

The bond is a classic Stellar asset with `AUTH_REQUIRED`, `AUTH_REVOCABLE`
and `AUTH_CLAWBACK_ENABLED` set on the issuer. Every holder's trustline
rests in `AUTHORIZED_TO_MAINTAIN_LIABILITIES`: it can hold the bond but
cannot send or receive it. A transfer only works inside a transaction the
issuer co-signs, where the issuer authorizes both trustlines, the payment
runs, and both trustlines go back to resting (the SEP-8 "sandwich").

Why not a SEP-41 token with transfer hooks:

- Wallets, Horizon, explorers and anchors already understand classic assets
  and SEP-8. A custom token needs custom support in every one of them.
- Freeze and clawback are protocol features (CAP-18, CAP-35) with known
  semantics, not admin functions we would have to get right ourselves.
- The Stellar Asset Contract (SAC) gives Soroban access to the same asset,
  with the same flags enforced. That last point is the one this design leans
  on, so it is tested, not assumed (below).

## Soroban cannot be used to skip the approval server

If a holder could call the SAC's `transfer` directly, SEP-8 would be
decorative. It can't, because the SAC enforces the trustline's flags:

| What | Where shown | Result |
|---|---|---|
| Holder at rest calls `SAC.transfer` | testnet run (kinbond-backend `docs/testnet-run.json`) | `Error(Contract, #11)`, which is `BalanceDeauthorizedError` in soroban-env-host's `contract_error.rs` |
| Holder at rest sends a plain classic payment | same run | `tx_failed` / `op_not_authorized` |
| `SAC.authorized(holder)` for a holder at rest | same run | `false` |
| A contract address receiving the bond under `AUTH_REQUIRED` | `sac_behaviour.rs` | mint fails until the issuer calls `set_authorized(contract, true)` |
| Deauthorized contract balance | `sac_behaviour.rs` | frozen in both directions; contract balances have no middle "maintain liabilities" state |
| Clawback from a frozen contract balance | `sac_behaviour.rs` | works |
| Setting `AUTH_CLAWBACK_ENABLED` after a balance exists | `sac_behaviour.rs` | that balance cannot be clawed back, so the issuer sets all three flags before any trustline exists |

The `sac_behaviour.rs` tests pin host behaviour, not our code. If an SDK or
protocol upgrade changes any of it, they fail.

## Coupons: a Merkle root per period over a closed register

The SAC has no balance checkpoints, so a contract can't ask "what did this
account hold at the record date?". Two ways around that:

1. A wrapper token that checkpoints balances. That means a second asset,
   and every holder has to wrap.
2. Freeze balances for a window and read them off-chain.

Bond registrars have always done option 2: the register closes before each
record date. Kinbond does the same. The approval server refuses every
transfer, including the distributor's, while a window is open. The
snapshot tool refuses to run outside one. Balances read during the window
are therefore the record-date balances. The only things that can still move
them are issuer actions (clawback, freeze), and those are what the hold
list is for.

The issuer builds one leaf per eligible holder and commits the root with
`open_period`, funding the full total in the same call:

```
leaf = sha256(0x00 || xdr(ScVal::Vec[contract, period: u32, holder, amount: i128]))
node = sha256(0x01 || min(a, b) || max(a, b))
```

- **Domain separation (0x00/0x01).** An internal node can never be presented
  as a leaf.
- **Sorted pairs.** A proof is a flat list of siblings, with no direction bits.
- **Contract address inside the leaf.** A proof for one deployment fails
  against another, even with the same root (tested).
- **Period inside the leaf.** A proof for period 1 fails in period 2 (tested).
- **The encoding is pinned by a shared vector.** The same constants are
  asserted in `test.rs` and in kinbond-backend's `merkle.test.ts`.

## Claims

- **Anyone may submit a claim.** The payout can only go to the holder in the
  leaf, so this is safe, and it lets the issuer push coupons to holders
  whose wallets never call contracts. The testnet run does exactly that:
  the distributor submits both holders' claims.
- **A claim never pays past the funded total.** `open_period` cannot check
  that `total` equals the sum of the leaves. If the root is wrong, holders
  can be under-paid, but the contract never pays out more than it was
  funded with for that period (tested).
- **Claims have a deadline.** After it, `sweep` returns the unclaimed
  remainder to the admin, once.

## Why the claim does not check the bond trustline

It is tempting to make `claim` call `SAC.authorized(holder)` and refuse
frozen holders. That would refuse *everyone*: a holder at rest reports
`false` (shown on testnet above). The SAC cannot tell "at rest" from
"frozen".

So eligibility is decided in two places instead:

1. **At the snapshot.** A trustline with neither flag set (frozen or never
   admitted) gets no leaf. Neither does an investor who is not approved in
   the register.
2. **After the snapshot.** The compliance role can `hold` a holder, which
   blocks their claims in every period until `release`. Whatever is still
   held at the deadline is swept back.

## Keeping periods live: storage TTL

Soroban storage isn't permanent. Every entry has a time to live, and an
entry that runs out is archived. It can be restored, and since protocol 23
a transaction can restore what it touches automatically, but the submitter
pays for that and has to be using a client that handles it. A holder
claiming a coupon shouldn't need to know any of this.

So a period is kept live for its whole claim window:

- `open_period` extends the period entry and the contract instance through
  the deadline, plus about 30 days of margin, capped at the network's
  maximum TTL. Every claim does the same again, and so does each claim's
  "already claimed" marker, which only has to outlive the window.
- The deadline is turned into ledgers at 5 seconds a ledger. The 30-day
  margin covers ledgers closing somewhat faster than that.
- `extend_period(period)` repeats the extension and needs no signature,
  because all it does is pay rent. A keeper (the issuer, the portal, anyone)
  only has to call it when a deadline is further out than the network
  maximum, or to keep an unswept period live after its deadline so it can
  still be swept. Unknown and swept periods are ignored.

The contract's payout balance lives in the payout token's contract, not
here, so these calls don't extend it. Anyone can extend any entry with an
`ExtendFootprintTTL` operation (`stellar contract extend`), and a keeper
should do that for the distributor's payout balance on long windows.

## Roles

| Role | Can |
|---|---|
| admin | `open_period`, `sweep`, `set_compliance`, `propose_admin` |
| compliance | `hold`, `release` |
| pending admin | `accept_admin` (two-step, so a typo can't strand open periods' funds) |
| anyone | `claim`, `extend_period`, reads |

## Redemption at maturity

A bond also has to be repaid. The constraint is the same as for
transfers: a holder at rest can't move the bond, and neither can a contract
the holder calls, because the SAC enforces the trustline flags. Two ways
round it were considered:

1. **The holder returns the bond in a SEP-8 sandwich payment to the issuer,
   and the server adds the payout.** This works, but it needs the approval
   server online at maturity and trusts it to add the right payout.
2. **A contract holds the SAC admin role and does the sandwich itself.**
   This is atomic, enforced on-chain, and needs no server.

We chose (2). The SAC's `set_authorized(false)` on a classic trustline sets
`AUTHORIZED_TO_MAINTAIN_LIABILITIES` rather than clearing every flag (see
`set_trustline_authorization` in soroban-env-host). So a holder who redeems
ends exactly at rest. The testnet run in kinbond-backend
(`docs/redemption-run.json`) reads the flags back from Horizon afterwards.

For holders who never redeem, clawback is the issuer's existing power,
available because every trustline is created after
`AUTH_CLAWBACK_ENABLED`. The contract uses it only after a published
grace period and converts it into a reserved escrow claim, so the holder
loses nothing by being unreachable. What the SAC admin role gives the
contract is narrow: it authorizes only the redeeming holder, in that
holder's own signed call, and claws back only through `force_redeem` after
`force_after`. The issuer keeps every classic power, and
`release_bond_admin` hands the role back.

### Keeping escrow live

An escrow can wait years. The holder was force-redeemed because they weren't
around, and nothing says when they'll come back. Storage that isn't touched
gets archived (see [Keeping periods live](#keeping-periods-live-storage-ttl)),
so:

- `force_redeem` extends the holder's escrow entry and the contract instance
  to the network's maximum TTL (3,110,400 ledgers on testnet today, about
  six months).
- `extend_owed(holder)` does it again, needs no signature, and does nothing
  for a holder with no escrow.
- **Keeper duty.** Until every escrow is claimed, the issuer (or anyone)
  should call `extend_owed` for each holder still owed, well inside the
  maximum TTL, for example monthly. To know who's owed, record the
  `force_redeemed` events when they happen (RPC servers only keep a few days
  of events), or simply call it for every investor on the register; it
  costs nothing for those without an escrow. The contract's payout balance
  lives in the payout token's contract, so extend that entry too, with
  `stellar contract extend`.

## What this does not do yet

- **Delivery-versus-payment secondary trades** (bond for USDC in one
  transaction). The approval server only signs a lone bond payment today.
- **Proof of reserves for the coupon account** before a period opens.
- **Wallet support.** SEP-8 needs the wallet to call the approval server;
  most wallets don't yet, so the testnet run plays the wallet in a script.

This is a testnet reference implementation. It is not an offer of
securities, and it has not been audited.
