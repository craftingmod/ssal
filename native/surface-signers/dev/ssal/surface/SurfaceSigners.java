package dev.ssal.surface;

import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import java.security.MessageDigest;

public final class SurfaceSigners {
    public static void main(String[] args) throws Exception {
        String packageId = args[0];
        // app_process has no app Context. Query the Host Package Manager over Binder.
        Object pm = Class.forName("android.app.ActivityThread").getMethod("getPackageManager").invoke(null);
        Class<?> api = Class.forName("android.content.pm.IPackageManager");
        PackageInfo info = (PackageInfo) api.getMethod("getPackageInfo", String.class, long.class, int.class)
                .invoke(pm, packageId, (long) PackageManager.GET_SIGNING_CERTIFICATES, 0);
        if (info == null) {
            System.out.println("missing");
            return;
        }
        if (!packageId.equals(info.packageName) || info.applicationInfo == null || info.sharedUserId != null) {
            throw new IllegalStateException("SsalSurface must have an exclusive Host app UID");
        }
        int uid = info.applicationInfo.uid;
        String[] packages = (String[]) api.getMethod("getPackagesForUid", int.class).invoke(pm, uid);
        if (uid < 10000 || uid >= 20000 || packages == null || packages.length != 1 || !packageId.equals(packages[0])) {
            throw new IllegalStateException("SsalSurface must have an exclusive Host app UID");
        }
        Signature[] signers = info.signingInfo == null ? null : info.signingInfo.getApkContentsSigners();
        if (signers == null || signers.length == 0) {
            throw new IllegalStateException("SsalSurface has no signing certificates");
        }
        MessageDigest sha256 = MessageDigest.getInstance("SHA-256");
        for (Signature signer : signers) {
            StringBuilder hex = new StringBuilder(64);
            for (byte b : sha256.digest(signer.toByteArray())) {
                hex.append(Character.forDigit((b >> 4) & 15, 16));
                hex.append(Character.forDigit(b & 15, 16));
            }
            System.out.println(hex);
        }
    }
}
