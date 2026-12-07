# PROTO-002 r2 review

Reviewer: main planner/specification reviewer `/root/astra_planner`, 9 October 2026.

**Decision: approve the [offline checksum inspector](PROTO-002-checksum-inspector.md) and [ten synthetic fixtures](../../../../tests/fixtures/specs/approved/fixtures/PROTO-002/manifest.json) for host implementation.** Formal isolation is not required under the owner's current team workflow. PROTO-001 r1 remains unchanged. Implementation and hardware acceptance are not implied by this specification approval.

Reviewed the sanitized OBS-002 header findings and the draft contract/fixtures. No vendor source, raw capture, full observed header, credentials or device interface was accessed. The reported 276/276 matches support two precise arithmetic relationships within one captured session. Prefix signature and channel semantics remain unknown; other sessions and versions are unverified.

| Artifact | SHA-256 |
| --- | --- |
| Source draft | `16d2f655b25581d09bd6f43b2158ec0cd692228dcd7c33ca018214c1db145bb7` |
| Approved contract | `60c404ac01e0400cdd30740c8ea2cf2c0afbb696b70aff0d891139b2d90a3071` |
| Approved fixture manifest | `b4f1c2f0d3d55c6604fe980c43e25b974241ee50ecb9a5a1a481ddf167ca3d2c` |

Independent verification used an MSB-first CRC implementation with polynomial `0x8005` and explicit input-byte/output-register bit reflection, separately written from the contract's LSB-first procedure. All ten file sizes and SHA-256 hashes matched. The standard nine-byte check gave `0xBB3D`, empty input gave zero, and all nine envelope fixture gating/body/header expectations matched. Fixture bytes were copied unchanged into the approved corpus; only manifest status was promoted.

The approved contract clarifies that a public byte-input API must establish PROTO-001 eligibility itself rather than trusting an unrelated caller-provided `match` result. This prevents short or mismatched inputs from being indexed using a fabricated classification. No other behavior was added during review.

Implementation acceptance: retain all 20 PROTO-001 fixture results unchanged; pass the ten PROTO-002 cases; test both `not_attempted` statuses for short, over-limit and extra-tail inputs; and verify that eligible malformed-JSON, invalid-UTF-8 and inspection-limited bodies still receive both independent CRC checks. Preserve the input and r1 result, including when one checksum mismatches. No signature validation, header repair, packet encoder, network interface or live command belongs in this packet. Run the repository's required tests, formatting and strict Clippy checks.

CRC equality proves neither authenticity nor device acceptance, safety or permission to send. Synthetic fixtures are not known wire-valid and must not be replayed. A second passive session is useful for later generalization; this narrowly scoped offline arithmetic inspector does not depend on that future observation.
