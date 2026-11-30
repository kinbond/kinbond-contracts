# Roadmap

What's next, roughly in order. Each item becomes issues when it's picked up.

## Next

- **Cheaper claimed-flags.** Each claim now writes one persistent
  `Claimed(period, holder)` entry, which pays rent for as long as it is
  kept. A bitmap keyed by leaf index (the index goes into the leaf) would
  pack 256 claims into one entry.
- **Claim to another address.** Let a holder, with their own auth, send
  the coupon somewhere else, for example a custodian or an anchor deposit
  address.

## Later

- Partial redemption: `redeem(holder, amount)`. Today a holder redeems
  their whole balance.
- Wire redemption into the investor portal and the coupon snapshot: retired
  bonds stop earning coupons automatically, because they're burned.

- Property tests and fuzzing for the Merkle verification and the over-claim cap.
- Several payout assets per period (for example USDC and EURC for holders
  in different corridors).
- Read-only `period_summary` for indexers and the investor portal.
