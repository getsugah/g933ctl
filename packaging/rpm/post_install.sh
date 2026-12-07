# Re-apply udev rules so the dongle is usable without unplugging it.
udevadm control --reload >/dev/null 2>&1 || :
udevadm trigger --subsystem-match=hidraw --action=change >/dev/null 2>&1 || :
