# Studio opaque photo-calibration setting

The pinned M1 activation caller reads exactly:

```json
{"method":"GET","url":"/v1/device/configs","params":{},"data":{"kv":["photoCalibrationValue"]}}
```

After existing guest admission, instruction-owner and reserved-ID checks, the
simulator returns `{"photoCalibrationValue": "<opaque text>"}`. No alias/type,
extra key, additional kv entry, other method or device-side write is accepted.
Other config getters retain their existing exact whitelists.

The independent operator command is
`{"action":"photo_calibration","value":"<opaque text>"}`. Exact keys and a
string are required. Strict UTF-8 encoding must succeed and use at most 4096
bytes. Lone surrogates, nonstrings and oversized values produce typed refusals
before mutation. The snapshot exposes `photo_calibration_value`. Supplied text is
preserved, including whitespace, combining characters and embedded control text.
Empty default and the 4096-byte limit are **model policy**, not firmware limits.

This read does not reserve motion or firmware state. It remains available while
a firmware plan is armed, staging, staged or upgrading. Setting and reading the
text do not change geometry, position, head offsets, Distance, job state or image
state. Ordinary reconnect and the model firmware reboot retain the value; full
operator reset restores empty text. This is not physical persistence evidence.

The original Studio consumer returns the property unchanged and stores it under
`m1-ultra-take-photo-params` using localStorage string conversion. The source-only
corpus also characterizes null/missing replies as `"null"`/`"undefined"`, and a
transport refusal as no cache write. Those cases do not widen model setter input.
Real-process empty/nonempty and refusal replies are replayed through that original
consumer with a prepopulated synthetic cache.

Source authority is [`simulator-camera-applicability-01`](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/simulator-camera-applicability-01): 27
pinned byte ranges and 22 executed original-fragment assertions. Implementation
evidence is [`simulator-photo-calibration-01`](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/simulator-photo-calibration-01). The original
photo workflow uses an external mobile message service and image-loading seams;
this getter neither implements that service nor asserts calibration validity.
The generic `media_stream` role still has no proven M1 capture/stream contract.
Camera/media imaging and application background workflows remain open in the
full twelve-family objective; no complete-family claim follows from this slice.
