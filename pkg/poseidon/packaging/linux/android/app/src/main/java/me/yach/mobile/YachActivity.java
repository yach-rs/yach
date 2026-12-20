package me.yach.mobile;

import android.Manifest;
import android.app.NativeActivity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.os.Build;
import android.os.Bundle;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

public final class YachActivity extends NativeActivity {
    static {
        System.loadLibrary("poseidon");
    }

    private static native void navigateBack();
    private static native void networkChanged();
    private static native boolean openNotification(String host, String target);
    private static native void voiceEvent(long token, int event);

    static void notifyVoice(long token, int event) { voiceEvent(token, event); }

    public int voicePermission(int kind) { return VoiceBridge.permission(this, kind); }
    public int voiceRequestPermission(long token, int kind) { return VoiceBridge.requestPermission(this, token, kind); }
    public boolean voiceCaptureAvailable() { return VoiceBridge.captureAvailable(this); }
    public boolean voiceDictationAvailable() { return VoiceBridge.dictationAvailable(this); }
    public boolean voiceSpeechAvailable() { return VoiceBridge.speechAvailable(this); }
    public int voiceStartCapture(long token) { return VoiceBridge.startCapture(this, token); }
    public Object[] voiceFinishCapture(long token) { return VoiceBridge.finishCapture(token); }
    public int voiceStartDictation(long token) { return VoiceBridge.startDictation(this, token); }
    public Object[] voiceFinishDictation(long token) { return VoiceBridge.finishDictation(token); }
    public void voiceCancel(long token) { VoiceBridge.cancel(token); }
    public int voiceSpeak(long token, String text) { return VoiceBridge.speak(this, token, text); }
    public void voiceStopSpeech() { VoiceBridge.stopSpeech(); }

    @Override protected void onPause() {
        super.onPause();
        voiceEvent(0, 0);
    }

    @Override public void onRequestPermissionsResult(int request, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(request, permissions, results);
        VoiceBridge.permissionResult(request, results);
    }
    private static final String NOTIFICATION_CHANNEL = "connected-host";
    private static final String NOTIFICATION_TARGET = "me.yach.mobile.NOTIFICATION_TARGET";
    private static final String NOTIFICATION_HOST = "me.yach.mobile.NOTIFICATION_HOST";
    private static final int LOCAL_NETWORK_REQUEST = 1702;

    private boolean canNavigateBack;
    private boolean requestedLocalNetwork;
    private OnBackInvokedCallback backCallback;
    private ConnectivityManager.NetworkCallback networkCallback;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        if (Build.VERSION.SDK_INT >= 24) {
            ConnectivityManager manager = (ConnectivityManager) getSystemService(CONNECTIVITY_SERVICE);
            if (manager != null) {
                networkCallback = new ConnectivityManager.NetworkCallback() {
                    @Override
                    public void onAvailable(Network network) {
                        networkChanged();
                    }

                    @Override
                    public void onLinkPropertiesChanged(Network network, LinkProperties linkProperties) {
                        networkChanged();
                    }

                    @Override
                    public void onLost(Network network) {
                        networkChanged();
                    }
                };
                manager.registerDefaultNetworkCallback(networkCallback);
            }
        }
    }

    @Override
    protected void onDestroy() {
        if (networkCallback != null) {
            ConnectivityManager manager = (ConnectivityManager) getSystemService(CONNECTIVITY_SERVICE);
            if (manager != null) {
                try {
                    manager.unregisterNetworkCallback(networkCallback);
                } catch (IllegalArgumentException ignored) {
                    // The callback may already have been unregistered.
                }
            }
            networkCallback = null;
        }
        super.onDestroy();
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (Build.VERSION.SDK_INT >= 37 && !requestedLocalNetwork
                && checkSelfPermission(Manifest.permission.ACCESS_LOCAL_NETWORK) != PackageManager.PERMISSION_GRANTED) {
            requestedLocalNetwork = true;
            requestPermissions(new String[] { Manifest.permission.ACCESS_LOCAL_NETWORK }, LOCAL_NETWORK_REQUEST);
        }
        networkChanged();
    }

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

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        openPendingNotification();
    }

    public void openPendingNotification() {
        runOnUiThread(() -> {
            Intent intent = getIntent();
            String host = intent.getStringExtra(NOTIFICATION_HOST);
            String target = intent.getStringExtra(NOTIFICATION_TARGET);
            if (host != null && target != null && openNotification(host, target)) {
                intent.removeExtra(NOTIFICATION_TARGET);
                intent.removeExtra(NOTIFICATION_HOST);
            }
        });
    }

    private SharedPreferences notificationPreferences() {
        return getSharedPreferences("notifications", MODE_PRIVATE);
    }

    public boolean notificationPreference(String key, boolean fallback) {
        return notificationPreferences().getBoolean(key, fallback);
    }

    public boolean setNotificationPreference(String key, boolean enabled) {
        if (!notificationPreferences().edit().putBoolean(key, enabled).commit()) return false;
        if (key.equals("enabled")) {
            if (!enabled) getSystemService(NotificationManager.class).cancelAll();
            if (enabled && Build.VERSION.SDK_INT >= 33
                    && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                runOnUiThread(() -> requestPermissions(new String[] { Manifest.permission.POST_NOTIFICATIONS }, 1701));
            }
        }
        return true;
    }

    public void clearHostNotifications() {
        getSystemService(NotificationManager.class).cancelAll();
    }

    public void cancelHostNotification(String tag) {
        getSystemService(NotificationManager.class).cancel(tag, 1);
    }

    @SuppressWarnings("deprecation")
    public void postHostNotification(String event, boolean fallback, String host, String target, String tag, String title) {
        if (!notificationPreference("enabled", false) || !notificationPreference(event, fallback)) return;
        if (Build.VERSION.SDK_INT >= 33
                && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) return;
        NotificationManager manager = getSystemService(NotificationManager.class);
        if (Build.VERSION.SDK_INT >= 24 && !manager.areNotificationsEnabled()) return;
        Notification.Builder builder;
        if (Build.VERSION.SDK_INT >= 26) {
            manager.createNotificationChannel(new NotificationChannel(
                    NOTIFICATION_CHANNEL, getApplicationInfo().loadLabel(getPackageManager()), NotificationManager.IMPORTANCE_DEFAULT));
            builder = new Notification.Builder(this, NOTIFICATION_CHANNEL);
        } else {
            builder = new Notification.Builder(this);
        }
        Intent intent = new Intent(this, YachActivity.class)
                .setFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP)
                .setData(new android.net.Uri.Builder().scheme("yach-notification").authority(host).appendPath(tag).build())
                .putExtra(NOTIFICATION_HOST, host)
                .putExtra(NOTIFICATION_TARGET, target);
        PendingIntent open = PendingIntent.getActivity(this, 0, intent,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        manager.notify(tag, 1, builder.setSmallIcon(R.drawable.yach_notification)
                .setContentTitle(title).setVisibility(Notification.VISIBILITY_PRIVATE)
                .setAutoCancel(true).setContentIntent(open).build());
    }

}
