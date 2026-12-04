//! `TransportStreamTimestamp`: whether an MPEG-TS file carries 4-byte timestamps.

use crate::name_enum::name_enum;

name_enum! {
    /// Whether an MPEG-TS file carries 4-byte timestamps (Jellyfin `TransportStreamTimestamp`).
    pub enum TransportStreamTimestamp {
        None,
        Zero,
        Valid,
    }
}
