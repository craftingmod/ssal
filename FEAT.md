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

## Not working
**ELSE**

* Hardware HAL like samsung pay module.
* Display brightness (Use host brightness)
* 

### Hardware Video Decode/Encode

Build `Android Codec 2.0 HAL` without `AOSP source` is seriously hard not enough to implement by own myself with small agent quota.

Use `com.android.media.swcodec` until someone show me how to implement hardware decoder easily.