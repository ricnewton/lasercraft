# Synthetic native Flip fixture

These files are unchanged copies of the prepared 17 October 2026 packet at
`target/flip-native-20261017`. They are setup inputs, not Studio output or proof
that a native Flip has passed. `fixture-setup.json` retains producer identity,
project hash, ordered selection roots and the independent expectation rule.

The self-contained project has nine shape kinds, a nested group and processing
settings. Its bitmap is the asymmetric UI-019 fixture; retained text uses the
repository's bundled, licensed Lato Regular (see `crates/model/assets/fonts/README.md`). The
Rectangle spans (10,10) to (290,290), enclosing the other authored objects and
fixing the aggregate reflection centre at (150,150). Expected documents were
prepared before any native Flip, using the literal world matrices
`[-1,0,0,1,300,0]` and `[1,0,0,-1,0,300]`. They preserve local object payloads,
IDs, ordering, groups and settings. They do not invoke production bounds or Flip.

| File | SHA-256 |
| --- | --- |
| all-nine.lasercraft | 7c68784d4bc8cc3cb7d2be03ce9fd1112c32a8034152bf17c5190e715f95ab98 |
| initial-document.json | 83ba66fbefb1be65e26f94343cdf48d9974ade5c4ddd422e4e87b922556c05d7 |
| expected-horizontal.json | 5238a9e304fcd3bb8bb30c6ac0f4737af9cbce3bbbf1e35ad317b217b093c3cb |
| expected-vertical.json | 462c6ddbc17d8a646cb8a7c9a85958c412e74de666dcfda26a613521a33ee848 |

All documents already use schema 20; no migration is assumed. The project stores
its bitmap bytes and document, while the font is a pinned bundled application
resource. This is editor acceptance data: the mixed text/bitmap project is not
an ordinary cutting or bitmap processing qualification fixture.
