// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use bitflags::bitflags;
use serde::{Deserialize, Serialize};

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct PermissionsMask: u32 {
        const SHELL          = 1 << 0;
        const DESKTOP_VIEW   = 1 << 1;
        const DESKTOP_INPUT  = 1 << 2;
        const FILE_READ      = 1 << 3;
        const FILE_WRITE     = 1 << 4;
        const CLIPBOARD      = 1 << 5;
        const SYSTEM_ACTIONS = 1 << 6;
    }
}

impl Serialize for PermissionsMask {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_u32(self.bits())
    }
}

impl<'de> Deserialize<'de> for PermissionsMask {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = u32::deserialize(deserializer)?;
        Ok(Self::from_bits_truncate(raw))
    }
}
