# Behavioral specification template

Copy this template for one protocol interaction or product behavior. All fields remain unknown until supported by evidence; do not fill them from an LLM's guesses.

## Identity and status

- Specification ID and revision:
- Capability and user outcome:
- Device model, hardware revision, module and accessories:
- Studio version, device plug-in version and firmware version:
- OS and transport:
- Status: hypothesis / observed / independently reproduced / approved for implementation
- Author and reviewer:

## Evidence

- Public source links or private evidence IDs:
- Capture or fixture hashes and collection date:
- Reproduction steps and initial state:
- Observed outcomes:
- Alternative explanations and unresolved questions:
- Provenance review and permission to include each fixture:

## Contract

- Preconditions and supported capabilities:
- Inputs, field types, ranges and units:
- Coordinate system, transforms and rounding:
- Framing, encoding and integrity checks:
- Authentication/session prerequisites without publishing secrets:
- Request/response correlation and asynchronous event ordering:
- Output and observable state transitions:
- Timeout, cancellation and reconnect semantics:
- Idempotency and whether retries are allowed:
- Error responses and unknown-field/version handling:
- Physical effects and required operator interaction:

## Acceptance cases

| Case | Input and initial state | Expected result | Evidence | Verification level |
| --- | --- | --- | --- | --- |
| Nominal | To specify | To specify | To collect | Unverified |
| Invalid input | To specify | To specify | To collect | Unverified |
| Interrupted operation | To specify | To specify | To collect | Unverified |
| Unsupported version | To specify | To specify | To collect | Unverified |

## Handoff review

- Behavioral description contains no copied proprietary implementation:
- Fixtures are suitable for the receiving implementation team:
- Unknowns are explicit and do not acquire invented defaults:
- Hardware effects require a separate attended qualification plan:
- Scope of completion claim:
