//! File layout as Sonarr/Radarr/Lidarr write it (L1): file kinds, sidecar
//! pairing, extras, and a small no-NFO fallback parser (ADR 0003,
//! docs/arr-layout.md). Pure functions on names; no IO.

pub mod extensions;
