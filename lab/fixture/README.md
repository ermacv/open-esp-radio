# What the laptop's radio needs of its host

`oer-lab-fixture` says where the launcher of the laptop's radio and its files are (`linux_net`), and builds its two
programs, `hostapd` and `udhcpc` (`cargo stand fixture build-hostapd|build-udhcpc`). They stand beside the runs of the LAB
service, which starts them without a checkout ([linux-net](../linux-net/README.md)). A build downloads its archive again
where it is absent or fails its digest, and does nothing where its inputs are the same.

`probe` is the requests and reports of `open-radio-probe` (`lab/fixture-helpers`), which runs from the checkout by the same
launcher.
