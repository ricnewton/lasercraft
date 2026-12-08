# Typed planar accessory preparation

The M1 Ultra vector job serializer accepts a resolved accessory context shared
by UI, CLI, MCP, session candidate preparation and the attended square runner.
It does not discover connected accessories or qualify physical operation.
Source derivation and isolated template hashes are recorded in the
planar research.

## Context and compatibility

`PlanarSetupProfile::M1Ultra20WNeutralOffline` retains its existing serialized
string and exact neutral job bytes. The explicit variant carries
`PlanarAccessories`: backpack, AP2 automatic, duct, purifier, later purifier,
and `HeadAirAssist::Off` or separate integer Cut/Score levels in 0–4. Head air is
the firmware's original (non-V2) Air Assist path: an `M15 S<level>` line in each
job element head.
Unknown fields and unsupported variants are rejected. Disabled head air
leaves the template slot empty; a defined zero emits `M15 S0`.

The characterized resolved tuples currently admitted are
75/500/3/2/50, 100/500/3/4/50 and 75/500/3/4/50. The third tuple covers
Unknown after Birch: cleared current detail gives backpack/AP2 fallbacks while
retained mode fields preserve purifier gear4. This is staged implementation coverage,
not the complete range of Studio accessory settings. Explicit preparation accepts vector
Score/Cut; raster retains the neutral branch until separately characterized.

An explicit context serializes as an externally tagged object, for example:

```json
{
  "m1_ultra20_w_explicit_planar": {
    "backpack": 100,
    "ap2_automatic": 500,
    "duct": 3,
    "purifier": 4,
    "purifier_later": 50,
    "head_air_assist": {"levels": {"cut": 4, "score": 1}}
  }
}
```

This is the `profile` field of `PlanarJobContext`; material category,
translation and optional manual Distance remain separate fields. The head-air
M15 command occurs before M4010/M204.

`air_pump_v2` (default false) is set when the laser reports Studio's V2 air pump
(`firmware.accessories.airassistV2_app` is truthy). Each head then also fills the
later V2 slot, after `M204 V0`: `M15 S3900` for Cut and `M15 S500` for Score, Fill
and images. These are Studio 1.9.11's values for its default V2 settings (cut flow
100% × 3900, score flow 500), read from the M1 Ultra extension 1.9.36. Studio
keeps the cut flow in client-local storage and lets the user lower it; Lasercraft
has no setting for that yet. The original level line is independent of the V2
slot and is still written when head air is on.
The shared serializer alone owns command composition.

## Material policy and current state

The retained Birch 1137 record recommends metadata that resolves to
100/500/3/4/50 under Recommended/automatic/default choices. AP2 material zero
uses automatic fallback 500. Catalogue metadata does not establish actual
instance overrides, enabled air-assist product, physical AUTO selection or
Distance. Those facts remain separate provenance.

The square runner's explicit branch binds Birch 1137, recipe 1087248,
3 mm, 90%, 6 mm/s and one pass to the retained response digest. Its trusted
operator sidecar records selected policy, reviewed overrides and observation
time; these declarations are not an automatic hardware discovery result.
The existing placement/calibration, identity, freshness, physical setup,
exclusive ownership and attended admission checks remain in force.

## Candidate review

Prepared candidates retain the exact typed context and the emitted G-code and
archive digests. Context edits require new preparation and candidate review,
including when two contexts happen to emit identical bytes. Document revision
and connection/attempt guards remain independent. Frontends display the
resolved choices and call the same controllers; they do not append commands.

Offline tests compare the head-air slot against isolated Studio head hashes and
exercise strict deserialization, neutral compatibility, shared adapter digests,
candidate invalidation and runner mismatches. Device acceptance and the first
physical cut remain separate attended evidence.

## Internal material-default resolution

`ProcessAccessoryPolicy` keeps a neutral fixture, an explicit resolved override,
and a source-derived combined-default policy distinct. The last is an internal
assumption: backpack Recommended, automatic AP2, unmuted duct defaults, retained
purifier mode values and head Air Assist off. It is not a Studio global control,
installed-accessory detection, or a new ordinary Process default. The shared
ordinary selection now retains this policy identity, resolves it against the
guarded document and preserves it when the GUI adopts an attached selection.
Faithful per-accessory controls remain pending settings qualification.

`OrdinaryProcessSelection` serializes `accessory_policy`, material and placement.
Profile-based (`profile`) input maps to an equivalent neutral or explicit policy; a request
containing both fields refuses. The setter validates under the session's document
and selection guards, and preparation resolves again from its captured source.
Policy changes invalidate candidates, previews and estimates even when their
resolved bytes match. Material edits recompute source recommendations while
preserving explicit overrides. New/Open reset the transient selection. The
neutral-only disconnected placement preset is never inferred for source defaults.
The ordinary UI default remains neutral; no global Recommended control is added.

Backpack/AP2 read only current material detail; Unknown ignores their retained
metadata. Missing/nonfinite backpack falls back to75, but finite zero does not.
AP2 nonpositive/missing values fall back to500; positive values are multiplied
by10, rounded and clamped to1–1000. Retained fan/purifier zero uses default3/2.
Later purifier requires a nonzero material ID and a truthy recommendation,
otherwise50. Fractional command gears and unqualified resolved tuples refuse;
no truncation or substitution into the admitted tuple list occurs.

Pinned UI source establishes separate connected accessory controls: backpack
Recommended/Normal/Turbo, large purifier levels and later purifier auto/manual.
AP2 Mini is hidden in this Studio build. The device settings entry opens My devices
when disconnected. See the accessory reference evidence for the observed offline
state; connected controls still require a matching-state simulator comparison.

### M1 accessory UI scope

The pinned accessory API map for ZH009 registers duct46, ductV3(4E), large
purifier45, later purifier4C and Air Assist V2(40). It does **not** register
backpack APIs; the generic backpack component belongs to a different supported
model mapping (GS006). Do not fabricate a backpack inventory for M1 or interpret
the serializer's backpack command slot as proof of an M1 settings control.

M1 uses the older accessory mechanism. Wired inventory comes from machineInfo's
`firmware.accessories`, with strict true status entries when either accessory
status map is present. Dongle inventory requires the dongle firmware key and a
source-qualified `M9098` parts/control reply. A connected inventory and its getters
must agree; a generic rendered row alone does not qualify accessory support.
The outer response framing and supported duct fixture still need independent
transport comparison before simulator implementation.
