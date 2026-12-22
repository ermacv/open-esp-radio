use super::WifiCold;
use crate::system::root::RadioHardware;

/// The partition round-trips through the cold owner without MMIO.
#[test]
fn a_cold_client_returns_its_partition() {
    let (_radio, partitions) =
        RadioHardware::for_host_test().split(crate::system::root::host_place());
    let (cold, rx_dma) = WifiCold::from_partition(partitions.wifi);
    let _partition = cold.into_partition(rx_dma);
}

/// A running epoch reunites into the same clocked client without MMIO.
#[test]
fn a_running_epoch_reunites_with_its_clocked_client() {
    let (_radio, partitions) =
        RadioHardware::for_host_test().split(crate::system::root::host_place());
    let clocked = super::WifiClocked::for_host_test(WifiCold::from_partition(partitions.wifi).0);
    let (runtime, clocks) = clocked.into_running();
    let _clocked = super::WifiClocked::from_running(runtime, clocks);
}
