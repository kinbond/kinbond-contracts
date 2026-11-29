# Roadmap

What's next, roughly in order. Each item becomes issues when it's picked up.

## Next

- **Principal redemption at maturity.** A redemption contract that pays
  face value against bonds returned to the issuer, with the same
  eligibility and hold rules as coupons. Open question: the holder returns
  the bond through a SEP-8 sandwich payment to the issuer, or the issuer
  claws back at maturity, and which is fairer to a holder who can't be
  reached.
- **Cheaper claimed-flags.** Each claim now writes one persistent
  `Claimed(period, holder)` entry, which pays rent for as long as it is
  kept. A bitmap keyed by leaf index (the index goes into the leaf) would
  pack 256 claims into one entry.
- **Claim to another address.** Let a holder, with their own auth, send
  the coupon somewhere else, for example a custodian or an anchor deposit
  address.

## Later

- Property tests and fuzzing for the Merkle verification and the over-claim cap.
- Several payout assets per period (for example USDC and EURC for holders
  in different corridors).
- Read-only `period_summary` for indexers and the investor portal.
