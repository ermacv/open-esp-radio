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

/// A running epoch reunites into the same clocked client without MMIO,
/// keeping its initialized status.
#[test]
fn a_running_epoch_reunites_with_its_clocked_client() {
    let (_radio, partitions) =
        RadioHardware::for_host_test().split(crate::system::root::host_place());
    let clocked = super::WifiClocked::for_host_test(WifiCold::from_partition(partitions.wifi).0);
    let (runtime, clocks) = clocked.into_running();
    let clocked = super::WifiClocked::from_running(runtime, clocks);
    assert_eq!(
        clocked.initialized(),
        super::WifiInitialization::Uninitialized
    );
}

/// The runtime channel capability borrows the shared PHY from the radio
/// domain and ends with it.
#[test]
fn the_runtime_channel_capability_borrows_the_lease() {
    let (mut radio, partitions) =
        RadioHardware::for_host_test().split(crate::system::root::host_place());
    let clocked = super::WifiClocked::for_host_test(WifiCold::from_partition(partitions.wifi).0);
    let (mut runtime, _clocks) = clocked.into_running();
    let domain = &mut radio;
    let mut platform = ();
    let channel = runtime.channel_hal(&mut platform, domain);
    drop(channel);
    let _mac = runtime.wifi_mac_hal();
}
