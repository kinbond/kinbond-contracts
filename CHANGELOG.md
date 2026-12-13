# Changelog

All notable changes to this repository. Versions follow semver; 0.x means
the interface may still change.

## [Unreleased]

## [0.2.0] - 2026-12-13

### Added
- `redemption` contract. As the bond SAC's admin it lets a holder redeem
  after maturity in one atomic call: authorize the trustline, burn the
  balance, return the trustline to rest, pay face value (with an optional
  premium). After a grace period the admin claws back holders who never
  acted, and their face value is held in reserved escrow for them to
  claim. Holds, surplus-only withdrawal, and handing the SAC admin back.
- `coupon-distributor`: `extend_period(period)`, which anyone may call to
  keep a period's storage live through its deadline.
- `redemption`: `extend_owed(holder)`, which anyone may call to keep an
  unclaimed escrow live.

### Fixed
- A coupon period's storage, its claimed markers and the contract instance
  lived ~30 days from their last write, so a long claim window with no
  claims could outlast them. They're now extended through the deadline
  (plus margin, capped at the network maximum) when the period opens and
  on every claim (#10).
- A force-redeemed holder's escrow lived ~30 days unless touched, though it
  may wait years for a claim. `force_redeem` now extends it and the
  instance to the network maximum, and DESIGN.md describes the keeper duty
  (#11).

## [0.1.0] - 2026-11-29

### Added
- `coupon-distributor` contract: `open_period` (commit a Merkle root and
  fund the period), `claim` (anyone may submit; pays the holder in the
  leaf), `sweep` after the deadline, compliance `hold` / `release`, and
  two-step admin handover.
- Events for every state change, with period and holder as topics.
- Leaf and node encoding pinned by a test vector shared with kinbond-backend.
- `sac_behaviour.rs`: tests pinning how the Stellar Asset Contract treats
  an `AUTH_REQUIRED` asset held by contracts.
- Testnet deployment, used for the end-to-end run recorded in
  kinbond-backend.
