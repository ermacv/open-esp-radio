//! The codes of Action frames: their categories, and each category's
//! actions.

use oer_portable_values_wire::octet_code;

octet_code! { "oer_protocols_ieee80211_wire::action";
    /// An Action frame's category: any octet, some of them named.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.4.1.11 (Action field).
    ActionCategory {
        /// Spectrum Management.
        SPECTRUM_MANAGEMENT = 0,
        /// Block Ack.
        BLOCK_ACK = 3,
        /// Public.
        PUBLIC = 4,
        /// SA Query.
        SA_QUERY = 8,
        /// Protected Dual of Public Action: a Public Action that is robust.
        ///
        /// SOURCE: IEEE Std 802.11-2024, 9.6.10 and Table 9-81 (Category values).
        PROTECTED_DUAL_OF_PUBLIC_ACTION = 9,
        /// Wireless Network Management.
        WNM = 10,
        /// S1G, which carries TWT.
        ///
        /// SOURCE: Linux v6.1 `include/linux/ieee80211.h`.
        S1G = 22,
        /// Protected HE.
        ///
        /// SOURCE: IEEE Std 802.11-2024, Table 9-81 (Category values).
        PROTECTED_HE = 31,
        /// Vendor-specific.
        VENDOR_SPECIFIC = 127,
    }
}

impl ActionCategory {
    /// Whether an Action frame of this category is robust.
    ///
    /// SOURCE(esp32s31): complete pinned
    /// `libnet80211[ieee80211_sta.o]::ieee80211_is_action_category_robust`.
    pub const fn is_robust(self) -> bool {
        // Not robust: Public, HT (7), Unprotected WNM (11), Self-protected
        // (15), 20, 21, S1G and Vendor-specific.
        !matches!(self.0, 4 | 7 | 11 | 15 | 20 | 21 | 22 | 127)
    }
}

octet_code! { "oer_protocols_ieee80211_wire::action";
    /// An action of the Spectrum Management category.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.6.2 (Spectrum Management Action frame
    /// details).
    SpectrumManagementAction {
        /// Spectrum Measurement Request.
        MEASUREMENT_REQUEST = 0,
        /// Spectrum Measurement Report.
        MEASUREMENT_REPORT = 1,
        /// TPC Request.
        TPC_REQUEST = 2,
        /// TPC Report.
        TPC_REPORT = 3,
        /// Channel Switch Announcement.
        CHANNEL_SWITCH_ANNOUNCEMENT = 4,
    }
}

octet_code! { "oer_protocols_ieee80211_wire::action";
    /// An action of the Block Ack category.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.6.4.1 (Block Ack Action field values).
    BlockAckActionCode {
        /// ADDBA Request.
        ADDBA_REQUEST = 0,
        /// ADDBA Response.
        ADDBA_RESPONSE = 1,
        /// DELBA.
        DELBA = 2,
    }
}

octet_code! { "oer_protocols_ieee80211_wire::action";
    /// An action of the Public category.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.6.7.1 (Public Action frames).
    PublicAction {
        /// 20/40 BSS Coexistence Management.
        COEXISTENCE_MANAGEMENT = 0,
        /// Extended Channel Switch Announcement.
        EXTENDED_CHANNEL_SWITCH_ANNOUNCEMENT = 4,
        /// FTM Request.
        FTM_REQUEST = 32,
        /// FTM.
        FTM = 33,
    }
}

octet_code! { "oer_protocols_ieee80211_wire::action";
    /// An action of the SA Query category.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.6.9.1 (SA Query Action field
    /// values).
    SaQueryAction {
        /// SA Query Request.
        REQUEST = 0,
        /// SA Query Response.
        RESPONSE = 1,
    }
}

octet_code! { "oer_protocols_ieee80211_wire::action";
    /// An action of the WNM category.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.6.13.1 (WNM Action field values).
    WnmAction {
        /// BSS Transition Management Request.
        BSS_TRANSITION_MANAGEMENT_REQUEST = 7,
        /// BSS Transition Management Response.
        BSS_TRANSITION_MANAGEMENT_RESPONSE = 8,
    }
}

octet_code! { "oer_protocols_ieee80211_wire::action";
    /// An action of the S1G category.
    ///
    /// SOURCE: Linux v6.1 `include/linux/ieee80211.h`.
    S1gAction {
        /// TWT Setup.
        TWT_SETUP = 6,
        /// TWT Teardown.
        TWT_TEARDOWN = 7,
    }
}

octet_code! { "oer_protocols_ieee80211_wire::action";
    /// An action of the Protected HE category.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.6.32.1 (Protected HE Action field values).
    ProtectedHeAction {
        /// HE BSS Color Change Announcement.
        BSS_COLOR_CHANGE_ANNOUNCEMENT = 0,
    }
}
