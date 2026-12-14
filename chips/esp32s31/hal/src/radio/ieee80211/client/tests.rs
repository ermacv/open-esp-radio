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

/// The runtime channel capability borrows the shared PHY from the radio
/// domain and ends with it.
#[test]
fn the_runtime_channel_capability_borrows_the_lease() {
    let (mut radio, partitions) =
        RadioHardware::for_host_test().split(crate::system::root::host_place());
    let mut right = partitions.phy;
    let mut bus = partitions.analog;
    let sensor = partitions.sensor;
    let clocked = super::WifiClocked::for_host_test(WifiCold::from_partition(partitions.wifi).0);
    let (mut runtime, _clocks) = clocked.into_running();
    let domain = &mut radio;
    let mut platform = ();
    let _channel = runtime.channel_hal(
        &mut platform,
        domain,
        &mut bus,
        sensor.reader_taken_as_powered(),
        &mut right,
    );
    let _mac = runtime.wifi_mac_hal();
}
