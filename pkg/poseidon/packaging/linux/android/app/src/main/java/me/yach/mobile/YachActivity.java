package me.yach.mobile;

import android.Manifest;
import android.app.NativeActivity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.content.Context;
import android.content.pm.PackageManager;
import android.os.Build;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

public final class YachActivity extends NativeActivity {
    private static final int NOTIFICATION_PERMISSION = 1701;

    static {
        System.loadLibrary("poseidon");
    }

    private static native void notificationPermissionResult(boolean enabled);
    private static native void navigateBack();

    private boolean canNavigateBack;
    private OnBackInvokedCallback backCallback;

    public void setCanNavigateBack(boolean enabled) {
        runOnUiThread(() -> {
            if (canNavigateBack == enabled || isDestroyed()) return;
            canNavigateBack = enabled;
            if (Build.VERSION.SDK_INT >= 33) {
                OnBackInvokedDispatcher dispatcher = getOnBackInvokedDispatcher();
                if (enabled) {
                    backCallback = YachActivity::navigateBack;
                    dispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, backCallback);
                } else {
                    dispatcher.unregisterOnBackInvokedCallback(backCallback);
                    backCallback = null;
                }
            }
        });
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (canNavigateBack) navigateBack();
        else super.onBackPressed();
    }

    public void requestNotificationPermission() {
        runOnUiThread(() -> {
            if (Build.VERSION.SDK_INT >= 33
                    && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                            != PackageManager.PERMISSION_GRANTED) {
                requestPermissions(new String[] { Manifest.permission.POST_NOTIFICATIONS }, NOTIFICATION_PERMISSION);
            } else {
                notificationPermissionResult(notificationsEnabled());
            }
        });
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == NOTIFICATION_PERMISSION) {
            notificationPermissionResult(notificationsEnabled());
        }
    }

    private NotificationManager notifications() {
        return (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
    }

    private boolean notificationsEnabled() {
        return Build.VERSION.SDK_INT < 24 || notifications().areNotificationsEnabled();
    }

    public boolean postNotification(String channel, String channelName, int id, String title, String body) {
        if (!notificationsEnabled()) return false;
        NotificationManager manager = notifications();
        Notification.Builder builder;
        if (Build.VERSION.SDK_INT >= 26) {
            manager.createNotificationChannel(new NotificationChannel(
                    channel, channelName, NotificationManager.IMPORTANCE_HIGH));
            if (manager.getNotificationChannel(channel).getImportance() == NotificationManager.IMPORTANCE_NONE) {
                return false;
            }
            builder = new Notification.Builder(this, channel);
        } else {
            builder = new Notification.Builder(this).setPriority(Notification.PRIORITY_HIGH);
        }
        manager.notify(id, builder
                .setSmallIcon(R.drawable.yach_notification)
                .setContentTitle(title)
                .setContentText(body)
                .build());
        return true;
    }
}
