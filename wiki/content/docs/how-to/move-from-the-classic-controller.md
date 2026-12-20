---
title: How To Move From The Classic Controller
weight: 5
---

A backup of the classic UniFi Network application, a `.unf` file, restores into UniFi OS Server during setup or after it. Each way brings back the networks and the adopted devices in the backup; the image's tests restore a backup from UniFi Network 7.2.92 each way. Ubiquiti's [Backups and Migration in UniFi](https://help.ui.com/hc/en-us/articles/360008976393-Backups-and-Migration-in-UniFi) shows where the classic application downloads its backup.

Put the backup in the appdata volume's `import` folder before the container's first start, `/mnt/user/appdata/unifios/import` on Unraid, or name it with `UNIFIOS_IMPORT_FILE` ([Environment Variables](../../reference/environment-variables/)). The start reads the devices the backup has adopted, and while they include a USG, or another gateway UniFi Network 11 no longer supports, installs a build whose UniFi Network still supports it ([How To Choose A Version](../choose-a-version/#keep-a-usg-supported)).

## During setup, with a UI account

1. Start the container and open setup. Name the console and sign in to your UI account.
2. Setup shows **Import Your Existing UniFi Network**. **Finish** imports the backup, and **Continue Without Importing** finishes setup without it. Either way, the copy in `import` is removed.
3. Sign in once UniFi OS has finished the import. In the image's tests, which set setup up through its own requests, the owner's sign-in was refused for up to 20 minutes after the import.

The backup's own administrators do not become UniFi OS accounts.

Setup's first page also offers **Restore From Backup**, which signs in to a UI account and lists the backups that account keeps in the cloud. Its upload link takes a `.unf` file, and UniFi OS refuses the upload until a UI account is signed in.

## After setup, with any account

With a local account, chosen with **Proceed Without a UI Account**, setup does not offer the import, and the copy in `import` is removed when setup finishes. Keep another copy of the backup to restore it this way.

1. Sign in as setup's owner and open UniFi OS Server's **Control Plane**, **Backups** tab, at `https://<server>:11443/settings/control-plane/backups`.
2. Choose **Restore from Backup**, upload the `.unf` file in the **Restore Backup** panel, and restore it.
3. After the restore, setup's owner still signs in. The backup's own administrators do not become UniFi OS accounts.
