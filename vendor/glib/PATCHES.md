# Local security patch

This vendored `glib` 0.18.5 copy contains the upstream fix for the unsound
`VariantStrIter::impl_get` pointer argument. The patch changes the local
pointer binding to mutable and passes `&mut p` to `g_variant_get_child`.

The fix matches [gtk-rs/gtk-rs-core PR 1343](https://github.com/gtk-rs/gtk-rs-core/pull/1343)
and addresses [GHSA-wrw7-89jp-8q8g](https://github.com/advisories/GHSA-wrw7-89jp-8q8g).

The GTK 3 tray-icon dependency stack currently requires the 0.18 series, so
Cargo cannot select the upstream fixed 0.20 release. Remove this override and
the vendored copy when the Linux tray stack can use a fixed published version.
