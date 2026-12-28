//! Source-bound CPS-2 layer-order and object-priority planning.

use super::{
    CPS2_VISIBLE_X_START, CPS2_VISIBLE_Y_START, Cps2ObjectWiring, Cps2RegisterFile,
    Cps2RegisterFlag, Cps2RegisterWord, Cps2ResearchVideoError, Cps2ResearchVideoWiring,
    Cps2ScrollLayerWiring, Cps2TileSize,
};

const fn register(file: Cps2RegisterFile, offset: u8) -> Cps2RegisterWord {
    Cps2RegisterWord { file, offset }
}

const fn enable_flag(file: Cps2RegisterFile, offset: u8, mask: u16) -> Cps2RegisterFlag {
    Cps2RegisterFlag {
        register: register(file, offset),
        mask,
        active_high: true,
    }
}

/// Source-bound original 1944 selection of the common CPS-2 video wiring.
///
/// Its physical media profile is independent because its graphics banks are
/// mixed-size, while the currently attributed CPS-A/CPS-B register wiring is
/// the shared standard layout.
pub(super) fn nineteen_forty_four_research_wiring() -> Cps2ResearchVideoWiring {
    common_cps2_research_wiring()
}

/// Source-bound original 19XX selection of the common CPS-2 video wiring.
///
/// The research framebuffer preserves the board's native raster coordinates;
/// cabinet display rotation belongs to a future presentation boundary.
pub(super) fn nineteen_xx_research_wiring() -> Cps2ResearchVideoWiring {
    common_cps2_research_wiring()
}

/// Source-bound original Super Puzzle Fighter II Turbo selection of the common CPS-2 video wiring.
///
/// Its zero-filled graphics prefix is a media characteristic, not a different
/// CPS-A/CPS-B register layout; keeping this selector independent preserves
/// reviewable set ownership if later hardware evidence differs.
pub(super) fn spf2t_research_wiring() -> Cps2ResearchVideoWiring {
    common_cps2_research_wiring()
}

/// Source-bound original Dungeons & Dragons: Tower of Doom selection of the
/// common CPS-2 video wiring.
///
/// The source-specific selector keeps its mixed graphics bank layout distinct
/// from the currently shared CPS-A/CPS-B register attribution.
pub(super) fn ddtod_research_wiring() -> Cps2ResearchVideoWiring {
    common_cps2_research_wiring()
}

/// Source-bound qndream selection of the common CPS-2 video wiring.
pub(super) fn qndream_research_wiring() -> Cps2ResearchVideoWiring {
    common_cps2_research_wiring()
}

/// Source-bound original mvsc selection of the common CPS-2 video wiring.
///
/// This is intentionally a separate set selector even though its currently
/// attributed wiring facts match qndream. A later set-specific distinction can
/// therefore be reviewed without silently changing either layout.
pub(super) fn mvsc_research_wiring() -> Cps2ResearchVideoWiring {
    common_cps2_research_wiring()
}

/// Source-bound original ssf2 selection of the common CPS-2 video wiring.
///
/// The selector remains independent even though its currently attributed
/// wiring facts match the other registered CPS-2 sets.
pub(super) fn ssf2_research_wiring() -> Cps2ResearchVideoWiring {
    common_cps2_research_wiring()
}

/// Common register wiring used only by explicitly selected or structurally verified CPS-2
/// research media. It remains outside product board admission.
pub(super) fn common_cps2_research_wiring() -> Cps2ResearchVideoWiring {
    let layer_control = register(Cps2RegisterFile::CpsB, 0x26);
    let video_control = Cps2RegisterFile::CpsA;
    Cps2ResearchVideoWiring {
        viewport_x: CPS2_VISIBLE_X_START,
        viewport_y: CPS2_VISIBLE_Y_START,
        gfx_address_mask: 0x3ffff,
        layer_control_register: layer_control,
        backdrop_palette_index: 0x0bff,
        scroll_layers: [
            Cps2ScrollLayerWiring {
                tile_size: Cps2TileSize::Pixels8,
                map_base_register: register(Cps2RegisterFile::CpsA, 0x02),
                scroll_x_register: register(Cps2RegisterFile::CpsA, 0x0c),
                scroll_y_register: register(Cps2RegisterFile::CpsA, 0x0e),
                enabled: Some(enable_flag(Cps2RegisterFile::CpsB, 0x26, 0x02)),
                video_enabled: None,
                palette_entry_base: 0x0200,
                tile_code_mask: 0xffff,
                tile_code_offset: 0x2_0000,
            },
            Cps2ScrollLayerWiring {
                tile_size: Cps2TileSize::Pixels16,
                map_base_register: register(Cps2RegisterFile::CpsA, 0x04),
                scroll_x_register: register(Cps2RegisterFile::CpsA, 0x10),
                scroll_y_register: register(Cps2RegisterFile::CpsA, 0x12),
                enabled: Some(enable_flag(Cps2RegisterFile::CpsB, 0x26, 0x04)),
                video_enabled: Some(enable_flag(video_control, 0x22, 0x04)),
                palette_entry_base: 0x0400,
                tile_code_mask: 0xffff,
                tile_code_offset: 0x1_0000,
            },
            Cps2ScrollLayerWiring {
                tile_size: Cps2TileSize::Pixels32,
                map_base_register: register(Cps2RegisterFile::CpsA, 0x06),
                scroll_x_register: register(Cps2RegisterFile::CpsA, 0x14),
                scroll_y_register: register(Cps2RegisterFile::CpsA, 0x16),
                enabled: Some(enable_flag(Cps2RegisterFile::CpsB, 0x26, 0x08)),
                video_enabled: Some(enable_flag(video_control, 0x22, 0x08)),
                palette_entry_base: 0x0600,
                tile_code_mask: 0x3fff,
                tile_code_offset: 0x4000,
            },
        ],
        object: Cps2ObjectWiring {
            palette_entry_base: 0,
            tile_code_mask: 0x3ffff,
            tile_code_offset: 0,
            maximum_entries: 0x0400,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps2ResearchLayerPlan {
    pub tile_layers: [u8; 3],
    pub tile_priorities: [u8; 3],
    pub object_primasks: [u8; 8],
}

impl Cps2ResearchLayerPlan {
    pub fn decode(
        layer_control: u16,
        latched_object_priority: u16,
    ) -> Result<Self, Cps2ResearchVideoError> {
        let mut layers = [
            ((layer_control >> 6) & 3) as u8,
            ((layer_control >> 8) & 3) as u8,
            ((layer_control >> 10) & 3) as u8,
            ((layer_control >> 12) & 3) as u8,
        ];
        let mut priorities = layers
            .map(|layer| ((latched_object_priority >> (usize::from(layer) * 4)) & 0x0f) as u8);

        // CPS2 hardware software can expose transient or duplicate layer values while the
        // register is being programmed. Follow the board algorithm: shift the object layer out
        // of the first three drawing slots without inventing a permutation requirement.
        if layers[0] == 0 {
            layers[0] = layers[1];
            layers[1] = 0;
            priorities[0] = priorities[1];
        }
        if layers[1] == 0 {
            layers[1] = layers[2];
            layers[2] = 0;
            priorities[1] = priorities[2];
        }
        if layers[2] == 0 {
            layers[2] = layers[3];
            layers[3] = 0;
            priorities[2] = priorities[3];
        }

        let tile_layers = [layers[0], layers[1], layers[2]];
        let tile_priorities = [priorities[0], priorities[1], priorities[2]];

        let [bottom_priority, middle_priority, top_priority] = tile_priorities;
        let mut bottom_mask = 0xaa;
        let mut middle_mask = 0xcc;
        if bottom_priority > middle_priority {
            bottom_mask &= !0x88;
        }
        if bottom_priority > top_priority {
            bottom_mask &= !0xa0;
        }
        if middle_priority > top_priority {
            middle_mask &= !0xc0;
        }

        let mut object_primasks = [0; 8];
        object_primasks[0] = 0xff;
        for priority in 1..8u8 {
            if priority <= bottom_priority
                && priority <= middle_priority
                && priority <= top_priority
            {
                object_primasks[usize::from(priority)] = 0xfe;
                continue;
            }
            let mut mask = 0;
            if priority <= bottom_priority {
                mask |= bottom_mask;
            }
            if priority <= middle_priority {
                mask |= middle_mask;
            }
            if priority <= top_priority {
                mask |= 0xf0;
            }
            object_primasks[usize::from(priority)] = mask;
        }

        Ok(Self {
            tile_layers,
            tile_priorities,
            object_primasks,
        })
    }

    pub const fn blocks_object_pixel(&self, object_priority: u8, layer_bits: u8) -> bool {
        if object_priority > 7 || layer_bits > 7 {
            return true;
        }
        self.object_primasks[object_priority as usize] & (1 << layer_bits) != 0
    }
}
