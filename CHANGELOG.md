# Changelog

All notable changes to this repository. Versions follow semver; 0.x means
the interface may still change.

## [Unreleased]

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
