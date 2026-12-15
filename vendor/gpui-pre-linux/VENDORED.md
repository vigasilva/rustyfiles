# GPUI Linux platform layer

Source: gpui-pre-linux 0.3.11 from crates.io, Apache-2.0.
Original crate checksum: 79cac5cbd3485c1e3db8eafd5dc69019188f5cb0a39846946af772efa386f624.

Local change: attach a shared-memory icon surface to outbound Wayland file drags
and destroy it when the drag finishes or is cancelled. Revisit this patch when
updating GPUI.
