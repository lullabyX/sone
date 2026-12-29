# SONE Cast receiver

The page Chromecasts load when SONE casts. It plays SONE's stream and shows the
track SONE sends with each track change.

## 1. Host the page

Serve this folder over HTTPS, e.g. on GitHub Pages. Note the URL of
`index.html`, e.g. `https://<user>.github.io/sone-receiver/index.html`.

## 2. Register the app

1. Sign in to the [Google Cast SDK Developer Console](https://cast.google.com/publish).
   Registration is a one-time, non-refundable $5 fee. The account email can't be
   changed later, so use a dedicated SONE address.
2. Add a new application → **Custom Receiver**, name it `SONE`, and set the
   receiver URL from step 1.
3. Copy the **Application ID**.

## 3. Register test devices

Until the app is published it only runs on registered devices.

1. Devices → add the device's serial number.
   - Google TV / Android TV: use the **software (Cast) serial**. Enable developer
     mode by clicking **Android TV OS build** (Settings > System > About) several
     times, then read the serial in Settings > Device Preferences > Google Cast or
     Settings > System > Cast. A factory reset changes this serial; register it
     again afterwards.
   - Other devices: cast the Developer Console page to the device to show the serial.
2. Wait 15 minutes until the device shows **Ready for Testing**.
3. Power-cycle the device (unplug and replug).

## 4. Publish

Fill in all required application information, then click **Publish**. The app
then works on every Cast device.

## 5. Build SONE with the app id

```sh
SONE_CAST_APP_ID=<id> pnpm tauri build
```

Without `SONE_CAST_APP_ID`, SONE uses the Default Media Receiver.
