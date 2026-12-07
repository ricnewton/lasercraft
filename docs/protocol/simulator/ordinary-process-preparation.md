# Shared ordinary Process preparation resolution

11 October 2026. Astra-reviewed next production packet; not implemented yet.
The [captured square case](../../../tests/fixtures/protocol/fixtures/process-square/case.json) and independent
[compiler comparison](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/workflow-reset/process-parity-conformance/README.md)
resolve the ordinary disconnected Unknown Material setup for pinned Studio1.9.11 /
M1 Ultra1.9.36. Keep visible Unknown Material; compilation policy does not identify
an actual workpiece as plastic.

## Typed input and result

Introduce a shared preparation resolver above the unchanged explicit compiler:

- ProcessMaterialSelection: UnknownWithoutDetail or ExplicitCategory(Wood/Plastic).
  Strict tagged deserialization; missing selection is an error. A present but
  unsupported detail must not be misrepresented as absent or defaulted Plastic.
- ProcessPlacementSelection: PinnedM1Ultra20WOfflineDefault, ExplicitOffline
  (PlanarTranslation), or DocumentCoordinates.
- Input also carries explicit setup profile and manual Distance.
- Result carries resolved PlanarJobContext plus material and placement provenance.

UnknownWithoutDetail resolves Plastic with AbsentMaterialDetailPlasticBranch
provenance. Explicit Wood/Plastic preserve their existing category and distinct
provenance. The named offline preset resolves X29/Y0 only for its characterized
neutral planar20W profile, with pinned reference provenance. Explicit translation
(including zero) stays explicit; DocumentCoordinates stays X0/Y0. Do not change
PlanarTranslation defaults or the compiler deduction logic.

Add an ordinary Process preparation entrypoint in the shared Controller/Session
above existing prepare_job/prepare_upload contracts, retaining those explicit
APIs. Bind resolution provenance to the prepared candidate; do not leave it only
in GPUI state. Use the same resolved context for preview and candidate. Existing
candidate/context/generation/G-code hash and document-revision guards remain.
Changing material or placement while preparation runs invalidates obsolete
completion. Unknown UI must not serialize arbitrary unsupported material as the
absence case.

Retained physical placement continues through existing observed setup and permit
paths. The offline preset cannot produce or replace an observation, capsule or
physical authorization. Connected setups lacking explicit supported context stay
guarded rather than borrowing the offline default. Keep retained-placement
Unknown admission separate for this packet. Estimate algorithm remains separate;
00:00:08 is a captured UI result, not a constant suitable for other jobs.

## Required proof

1. Real squareSVG with UnknownWithoutDetail + named offline preset + Cut1/16/1 +
   Distance10 produces exact641bytes and SHA09c543f11e8594fdd0701fc664c9d9f75db27a47ae2afb71565f27767c0c243a.
2. Explicit Plastic matches bytes but differs in provenance. Explicit Wood
   retains its distinct deduction vector.
3. Explicit zero and DocumentCoordinates stay zero, preserving known nonmatching
   placement output rather than silently correcting it.
4. Unsupported/present details and incompatible setup/preset combinations fail
   before candidate publication. Strict input schemas reject extra/unknown data.
5. Stale document or preparation-context completion cannot replace a current
   preview/candidate.
6. Attached CLI and MCP obtain identical context/provenance/hash through the
   shared resolver. Fresh native GPUI pointer/keyboard Unknown→Process→review
   proves the ordinary path without CLI-seeded input at two viewports.
7. Offline resolution creates no physical placement authority; existing physical
   admission rejects unqualified attempts.
8. Existing compiler and explicit-context tests remain unchanged and passing;
   format/relevant tests/strict Clippy and consequential review required.

Backend writer sequencing: rectangle-marking source writer currently owns shared
session/device files. This packet follows its frozen backend increment; no
concurrent writes to the same checkout or guards. Neither small packet completes
full Studio parity, the estimator, other tools or physical qualification.
