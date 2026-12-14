//! Source-derived ordinary planar accessory policy; never installed-device authority.
//! `SourceRecommended` is an internal combined-default assumption (backpack
//! Recommended, AP2 automatic, unmuted duct defaults and head air off), not
//! a global control present in Studio or an observation of accessory state.
//!
//! The current-detail backpack/AP2 consumers and retained mode gear consumers
//! deliberately differ. See lasercraft-research:notes/docs/research/xtool-planar-job-setup-contract.md
//! (Accessory assembler inputs) and studio-material-bindings-and-defaults.md §4.
use crate::{
    job::{HeadAirAssist, PlanarAccessories, PlanarJobError, PlanarSetupProfile},
    model::Document,
};
use serde::{Deserialize, Serialize};

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ProcessAccessoryPolicy {
    #[default]
    NeutralOffline,
    SourceRecommended,
    Explicit(PlanarAccessories),
}

impl ProcessAccessoryPolicy {
    pub fn resolve(self, document: &Document) -> Result<PlanarSetupProfile, PlanarJobError> {
        match self {
            Self::NeutralOffline => Ok(PlanarSetupProfile::M1Ultra20WNeutralOffline),
            Self::Explicit(accessories) => {
                accessories.validate()?;
                Ok(PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories))
            }
            Self::SourceRecommended => {
                let context = document.material_contexts.first();
                let detail = context.filter(|c| c.material.is_some());
                let backpack = detail
                    .and_then(|c| c.recommendations.backpack)
                    .filter(|n| n.is_finite())
                    .unwrap_or(75.);
                let ap2 = detail
                    .and_then(|c| c.recommendations.ap2_mini)
                    .filter(|n| n.is_finite() && *n > 0.)
                    .map_or(500., |n| (n * 10.).round().clamp(1., 1000.));
                let fan = context
                    .and_then(|c| c.recommendations.fan_gear)
                    .filter(|n| *n != 0)
                    .unwrap_or(3);
                let purifier = context
                    .and_then(|c| c.recommendations.purifier_gear)
                    .filter(|n| *n != 0)
                    .unwrap_or(2);
                let later = context
                    .filter(|c| c.material.as_ref().is_some_and(|m| m.id != 0))
                    .and_then(|c| c.recommendations.purifier_v3)
                    .filter(|n| *n != 0.)
                    .unwrap_or(50.);
                // The typed metadata permits fractional numbers. Command gears
                // are integers: refuse unsupported values rather than truncating.
                let accessories = PlanarAccessories {
                    backpack: exact_u16(backpack)?,
                    ap2_automatic: exact_u16(ap2)?,
                    duct: fan,
                    purifier,
                    purifier_later: u8::try_from(exact_u16(later)?)
                        .map_err(|_| PlanarJobError::InvalidContext)?,
                    head_air_assist: HeadAirAssist::Off,
                    air_pump_v2: false,
                    hot_pen: None,
                };
                accessories.validate()?;
                Ok(PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories))
            }
        }
    }
}

fn exact_u16(value: f64) -> Result<u16, PlanarJobError> {
    if !value.is_finite() || value < 0. || value > f64::from(u16::MAX) || value.fract() != 0. {
        return Err(PlanarJobError::InvalidContext);
    }
    Ok(value as u16)
}
