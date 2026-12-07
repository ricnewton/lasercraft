# Process details keyboard acceptance

Status: implemented with [bounded native acceptance](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/details-preparation-keyboard-20261018/README.md).
This closes the Preparation action gap in
the sectioned Details dialog; it does not establish complete Studio dialog
parity or keyboard coverage of Prepared job and Technical details.

Preparation must expose its visible, enabled actions through the dialog's
existing Tab/Shift+Tab scope, in visual order. Section navigation and Back remain
fixed. Numeric inputs keep their existing edit/validation behaviour. Every
focused body control must scroll into view and display a focus indication.
Switching sections must never traverse controls hidden in another section.

The action inventory is automatic Distance; retained-mode measurement and setup
acknowledgements; document/explicit-offset placement; preparation mode; Connect,
Disconnect, Load, Configure and Read placement; neutral/explicit accessory
choices; legacy air mode and individual Cut/Score adjustments; material category;
processing order; and local candidate preparation. Offset inputs appear only
for explicit offline placement. Legacy level adjustments are unavailable without
an explicit level context and at their respective numeric boundaries.

Use one activation route for pointer, Enter and Space. GPUI's normal focused
activation must not be duplicated by a key-down handler. Rendering, traversal and
dispatch must agree on enabled state; callbacks still apply existing controller
and local pending-operation guards. Keyboard access grants no new device or
processing authority and changes no accessory default.

Acceptance at 1100×740 and 1400×860:

- Native Tab and Shift+Tab reach visible action targets and reveal scrolled
  controls while fixed navigation and Back remain available.
- Enter/Space switch document/explicit offsets and preparation modes; visible
  X/Y inputs participate only when rendered. Disabled targets are skipped.
- An observable non-idempotent adjustment changes by exactly one step per
  activation, including refusal at a boundary; idempotent state equality alone
  does not prove exactly one activation.
- Native invalid Distance recovery, background shortcut isolation, section
  navigation, Escape and Back still work; the authored document remains unchanged
  by local preparation choices. Processing-order tests must account explicitly
  for their intended document mutation.
- A current ordinary or clipboard Process journey still prepares, uploads and
  completes through the independent simulator with its existing guards.
- Unit tests cover conditional traversal and unavailable actions. Retained
  screenshot observers reject missing focus, wrong control and hidden-state
  substitutes. Private runner receipts prove owned cleanup.

Device actions are exercised only against the private standalone simulator where
the test owns a reviewed setup. Omitted connected, retained-placement or pending
operation paths must be named as verification limits; source focus coverage is
not native acceptance of every action.
