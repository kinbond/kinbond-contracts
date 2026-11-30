# Changelog

All notable changes to this repository. Versions follow semver; 0.x means
the interface may still change.

## [Unreleased]

### Added
- `redemption` contract. As the bond SAC's admin it lets a holder redeem
  after maturity in one atomic call: authorize the trustline, burn the
  balance, return the trustline to rest, pay face value (with an optional
  premium). After a grace period the admin claws back holders who never
  acted, and their face value is held in reserved escrow for them to
  claim. Holds, surplus-only withdrawal, and handing the SAC admin back.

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
