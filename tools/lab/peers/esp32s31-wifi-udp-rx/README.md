# ESP32-S31 vendor UDP receiver

This ESP-IDF application turns an ESP32-S31 board into a vendor Wi-Fi
station that joins the stand's access point and counts the host's UDP load,
so that a Wi-Fi load scenario's RX levels run against the vendor driver and
IP stack on the same board as against the open station. The scenario that
drove it, `wifi-load`, is at the tag `legacy-unbuilt-2026-12-08`. The radio starts only on `JOIN`: a boot leaves it
off.

## Variants

Two catalog entries build this application against the ESP-IDF revision and
ESP32-S31 archives pinned in
[`chips/esp32s31/vendor/artifacts.toml`](../../../../chips/esp32s31/vendor/artifacts.toml),
with the HIL partition table (the application in `ota_0`) and the stand's
16 MB flash. They share `sdkconfig.defaults` and the source
`main/udp_rx.c` and differ only in how the load is consumed:

| Image | Project | Consumer |
| --- | --- | --- |
| `wifi-udp-rx-peer` | this directory | `socket`: a receiver task reads a BSD socket, copying each datagram out of the IP stack |
| `wifi-udp-rx-fast-peer` | [`../esp32s31-wifi-udp-rx-fast`](../esp32s31-wifi-udp-rx-fast) | `fast`: lwIP's thread counts each datagram through the raw UDP API and frees its buffer at once, without the socket queue, the task switch and the copy (`OER_UDP_RX_FAST`) |

The fast project builds from this directory's `sdkconfig.defaults` and
sources and names each of them in its `firmware.toml`'s `shared`, and both
entries name the HIL partition table there, so they take part in the build
recipes: a change to one makes every entry that reads it not current until
it is built again.

## Build and run

```console
cargo fw idf build wifi-udp-rx-peer
cargo fw idf build wifi-udp-rx-fast-peer
```

The host program that leased the board, the router and the air, wrote the
variant's bundle, applied the router's station profile with a generated
network and handed it to the peer in one `JOIN` line is the `wifi-load`
scenario at the tag `legacy-unbuilt-2026-12-08`. The network's name and passphrase are
never printed, stored or put in an argument.

`sdkconfig.defaults` sets the open station's receive conditions: AMPDU RX
on with a 16-MPDU Block Ack window, 32 static RX buffers (the open
station's large receive slots), power save off, HT only, 40 MHz, country
`DE` (channels 1 to 13). The IP stack's UDP and TCP/IP mailboxes hold 64
like ESP-IDF's iperf example for the ESP32-S31, and its statistics are on.
The vendor's reception statistics (`CONFIG_ESP_WIFI_ENABLE_WIFI_RX_STATS`)
are compiled in and enabled at `JOIN`.

## The link and the counters

One context owns the link: the console task. The Wi-Fi and IP event
handlers only post their events (associated, disconnected, address taken,
address lost) to its queue, in the event loop's order, and a handler that
cannot post one marks the state unknown for good. The state machine
([`main/link.c`](main/link.c), no SDK call) goes up only when every event
applied up to the last one pending after the joined link's facts were read
still says associated and addressed, and none of those events changed the
link since the read began (its epoch): a disconnection queued behind the
address is no join, and facts read on a link that went and came back are
read again on the new one, within the join's 30 s. Its host test is
[`test/link_test.c`](test/link_test.c); its Rust runner, which compiled it
with the host's C compiler, is `tests/peer_link.rs` of the `wifi-load`
scenario at the tag `legacy-unbuilt-2026-12-08`, and nothing in the tree runs it.

The IP stack's counters are read in lwIP's own thread (`tcpip_api_call`):
the run task samples them every 100 ms and adds up their 16-bit differences
in 64 bits.

## Line protocol

Lines end with `\n`. Every protocol line from the peer starts with `@`; the
host ignores any other output. At start the peer prints
`@READY protocol=3 target=esp32s31 app=wifi-udp-rx variant=socket|fast` and
`@ADDR <its station address>`. Each command is answered by `@OK <command>` or `@ERR <command>
<reason>`; a refused vendor call is named with its `esp_err_t`.

| Command | Effect |
| --- | --- |
| `SYNC` | Print `@READY` and `@ADDR` again. |
| `JOIN <channel> <ssid> <passphrase>` | Once per boot: join the WPA2 network on channel 1–13, HT40, power save off, and wait up to 30 s for the link to be up, connecting again after a disconnection meanwhile. Prints `@JOINED channel=<n> second=<n> rssi=<dBm> phymode=<n> ip=<a.b.c.d> disconnects=<n>` with the vendor's codes. A failed vendor call, or a failed read of the joined access point, mode or address, refuses the join. A later end of the link prints `@LOST state=<state> reason=<code> disconnects=<n>` and is not rejoined. |
| `RX <run> <port> <delay_ms> <window_ms> <drain_ms>` | Once the last run's end is confirmed, start counting run `run`'s load datagrams on UDP `port` for `delay_ms + window_ms + drain_ms`, those within the window apart, echo every probe (an echo request of any run) to its source as an echo reply, and answer. A run task takes the vendor's counters at the run's start, the window's start and end and the run's end (the MAC's hardware counters are cleared at the window's start and read at its end), then confirms that the counter stopped and completes the run with its id. Refused while a run is active (`running`), and for good once a counter did not confirm its stop (`counter-unconfirmed`). |
| `REPORT <run>` | Wait for run `run`'s completion, which must name it and confirm its stop, then print its counts and counters (below); `unknown-run` for another run. |
| `START <channel> <width>` | Once per boot instead of `JOIN`: start the station with no network, HT only, power save off, on `channel` at `width` MHz: 20 (channel 1–13, no secondary) or 40 (channel 5–13, the secondary channel below). For `REGS` and `TRACK` beside a running radio. |
| `REGS` | Print `@REGS started=<0/1> channel_tx_offset=<word> i2c_tx_rate=<word> radio_init=<word>`: the three words inside the Wi-Fi MAC block that the open driver's register model gives to the PHY and the shared radio (`WIFI_MAC` `0x400`, `0x48c`, `0xc24`), read now. |
| `RFPLL` | Print `@RFPLL started=<0/1> bytes=<32 hex digits>`: the RF PLL block's sixteen registers (analog I2C block `0x62`, host 1, registers `0x0`–`0xf`), each read now through ESP-IDF's `regi2c_ctrl_read_reg`, not the library's own bus calls. After `START`, the vendor's capacitor search has left its code there: `phy_read_pll_cap` reads register 5 and bit 2 of register 7, `phy_write_pll_cap` writes register 1 and bit 6 of register 2. |
| `CAL` | After `START`: read the calibration the vendor's registration stored (NVS namespace `phy`: `cal_version` and the `cal_data` blob, `esp_phy_calibration_data_t`), print it as one `@CAL` line, then erase it with `esp_phy_erase_cal_data_in_nvs()`, so that the next boot calibrates in full and stores again. `@CAL state=stored version=<v> data=<hex>` carries the blob's bytes 12..507 (the library's calibration state and its sum); a blob that is absent, of another length or of another version is `state=absent error=<code>`, `state=length length=<n> expected=<n>` or `state=version stored=<v> expected=<v>`, never data. |
| `TRACK forced\|light` | After `START`: one tracking pass of the vendor's (`phy_param_track_tot`, Wi-Fi's), under the PHY's lock as the library's timer runs it. `forced` sets the calibration tracking's debug threshold to 0 (bit 1 of `phy_param+0x1b0`, the threshold byte `+0x1b1`; SOURCE: `phy_cal_param_track`), so that its common and transmit branches are due; `light` leaves the vendor's 30. The bit is cleared after the pass either way. The pass skips every child while the RF is closed or the temperature sensor is in use (`phy_param+0x17`, `+0x195`; SOURCE: `phy_param_track_tot`); when no modem holds the PHY, as for the station without a network, the command opens the RF with `esp_phy_enable(PHY_MODEM_WIFI)` before the pass and closes it with `esp_phy_disable` after it, and leaves a held PHY as it is. Prints `@TRACK kind=<kind> opened=<0/1> modem=<flag> rf_closed=<byte> tsens=<byte> cycles=<n> micros=<n> rfpll=<0/1> power=<0/1> common=<0/1> transmit=<0/1> temperature=<n>`: whether it opened the RF, the modem flag and the gate's two bytes as the pass found them, the pass's CPU cycles and microseconds, the children the library's record of the pass names (`phy_debug_get_track_result`), and the temperature it read. Then one `@SPLIT` line: the pass by the procedures the link wraps (`main/split.c`, `-Wl,--wrap` in `main/CMakeLists.txt`): `<procedure>=<calls>/<cycles>` for `dcode` (`phy_dcode_cal_init`), `rx_gain` (`phy_set_rx_gain_table`), `tx_dc` (`phy_txdc_cal_pwdet_init`) and `tx_gain` (`phy_wifi_set_tx_gain_new`), each procedure's time including the procedures it calls; and `<procedure>.<leaf>=<calls>/<cycles>/<least>/<most>` (the least and most cycles of one call; a leaf with no call is not printed) for `force` (`phy_pbus_force_test`), `rxdc_min` (`phy_rxdc_est_min`), `bus` (`phy_i2c_readReg`, `phy_i2c_writeReg` and their `_Mask` forms) and `gain_mem` (`phy_write_gain_mem`), each under the innermost procedure running or `outside` all four. A wrap reaches only the calls the link resolves: from one object of the image to a symbol another object or the ROM's linker script defines; the ROM's calls inside itself (its force tests, `phy_dc_iq_est`, the SAR's reads) are not counted. |
| `DUMP` | `esp_wifi_statis_dump(WIFI_STATIS_ALL)` with INFO logging around it, between `@DUMP begin` and `@DUMP end error=<code>`: counts since boot, read after the drain. |

`REPORT` prints, every line with `run=<run>`:

- `@RX`: the load header's count, the tally the image and the host keep (a
  run's sequence numbers, the load service at the tag `legacy-unbuilt-2026-12-08`): distinct `datagrams` and `bytes`, those within the window
  (`window_datagrams`, `window_bytes`), `lost` (sequences up to the highest
  that never arrived), `reordered`, `duplicates`, `untracked` (at or past the
  peer's 2^18 sequences), `highest`, `foreign` datagrams, probes `echoed` and
  `echo_refused`, `receive_errors` of the socket, the first and last
  datagram's time from `RX` (`first_us`, `last_us`) and `window_us`.
- `@SPAN`: when the run task took the window's start and end and the run's
  end, from `RX` (`window_from_us`, `window_to_us`, `run_to_us`).
- `@LWIP span=window|run`: the IP stack's `link`, `ip` and `udp` received
  and dropped frames and `udp_memerr` over the window and over the run.
- `@WIFIRX span=window|run`: `esp_wifi_get_rx_statistics` for TID 0
  (`legacy`, `ht`, `ht_noeb` — MPDUs the driver had no buffer for —,
  `ht_retry`, `rx_isr`, `rx_nblks`, …) over the window and over the run.
- `@HWRX span=window`: `esp_test_get_hw_rx_statistics`, the MAC's receive
  counter registers (`rx_fcs_err`, `rx_mpdu`, `rx_datasuc`,
  `rx_buf_fullcnt`, `rx_fifo_ovfcnt`, the PHY's `brx_err`/`nrx_err` causes,
  …) over the window. They are 16-bit or 10-bit fields of the registers as
  the vendor reads them: a count at its field's limit may have wrapped.
- `@LINK state=up channel=<n> second=<n> rssi=<dBm> disconnects=<n>`, or
  `@LINK state=<idle|joining|down|faulted> disconnects=<n>`.

A getter the vendor refused prints its line with `error=<code>` instead.
