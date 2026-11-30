## Working

* Boot anim
* System boot (with Bootstrap)
* Launcher
* Calculator
* Webview
* Audio
* Vibration
* Sensor (including orientation)
* Camera
* Internet (via virtual Wifi)

### AdGuard HTTPS proxy

(TODO summary as 2~3 sentenses)

On the Host, use AdGuard's Automatic proxy mode and enable HTTPS filtering for
SsalSurface. When the Guest session is ready, tap **Enable HTTPS proxy** in its
SsalSurface notification and grant local network access if Android prompts for
it. In the Guest, point a CONNECT-capable HTTPS client at
`10.242.0.1:29397`.

To trust the Host's NoMount AdGuard Personal CA in a Guest profile, enable
`adguard_ca` before starting that profile. The setting defaults to `false`.

```sh
ssal config profile1 adguard_ca true
ssal config profile1 adguard_proxy true
```

At boot, Ssal adds only the Host's public DER certificate (`0f4ed297.0`) to
the Guest CA stores and keeps the existing Guest CAs. If the Host certificate
is missing, the enabled profile reports an error before the Guest starts.
The separate `adguard_proxy` option advertises a PAC URL on Guest Wi-Fi so
browsers using the Android proxy settings route HTTPS via SsalSurface. HTTP and
connections made when the proxy is unavailable use direct routing.

```sh
curl --proxy http://10.242.0.1:29397 https://example.com/
```

The proxy handles IPv4 TCP connections to port 443. The Guest session ending or
the **Stop proxy** action closes the listener and active tunnels.

## Not working
**ELSE**

* Hardware HAL like samsung pay module.
* Known limitations

## Known limitation
### Hardware Video Decode/Encode

Build `Android Codec 2.0 HAL` without `AOSP source` is seriously hard not enough to implement by own myself with small agent quota.

Use `com.android.media.swcodec` until someone show me how to implement hardware decoder easily.

### Brightness/Voulme adjust

Use host brightness/volume adjust and always use MAX volume on guest OS. (ignore brightness)