package me.yach.mobile;

import android.Manifest;
import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.MediaRecorder;
import android.os.Bundle;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.speech.RecognitionListener;
import android.speech.RecognizerIntent;
import android.speech.SpeechRecognizer;
import android.speech.tts.TextToSpeech;
import android.speech.tts.UtteranceProgressListener;
import android.speech.tts.Voice;

import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/** Worker-facing boundary; Android speech objects are owned by the main thread. */
public final class VoiceBridge {
    private static final int MAX = 4 * 1024 * 1024;
    private static final int REQUEST = 1703;
    private static final long DICTATION_FINALIZATION_MS = 5000;
    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static Slot capture, dictation, permission, speech;
    private static TextToSpeech tts;
    private static boolean ttsInitializing, localVoice;

    private static final class Slot {
        final long token;
        final CountDownLatch done = new CountDownLatch(1);
        volatile int result = 4;
        volatile Object value;
        volatile boolean ending;
        String finalText;
        long startedAt;
        AudioRecord recorder;
        SpeechRecognizer recognizer;
        Slot(long token) { this.token = token; }
        synchronized void complete(int result, Object value) {
            if (done.getCount() == 0) return;
            this.result = result;
            this.value = value;
            done.countDown();
        }
    }

    private static void await(Slot slot) {
        try { slot.done.await(); }
        catch (InterruptedException e) { Thread.currentThread().interrupt(); slot.complete(1, null); }
    }
    private static Object[] outcome(Slot slot) { return new Object[]{slot.result, slot.value}; }
    private static void limit(Slot slot, int hit) {
        synchronized (slot) {
            if (slot.done.getCount() == 0) return;
            slot.finalText = null;
            slot.complete(hit, null);
        }
        YachActivity.notifyVoice(slot.token, hit == 2 ? 1 : 2);
    }
    public static boolean captureAvailable(Activity a) {
        return a.getPackageManager().hasSystemFeature(PackageManager.FEATURE_MICROPHONE);
    }
    public static boolean dictationAvailable(Activity a) { return SpeechRecognizer.isRecognitionAvailable(a); }
    public static int permission(Activity a, int kind) {
        if (Build.VERSION.SDK_INT < 23) return 0;
        if (a.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) return 0;
        return a.getPreferences(0).getBoolean("voice_permission_requested", false) ? 1 : 2;
    }
    public static int requestPermission(Activity a, long token, int kind) {
        if (permission(a, kind) == 0) return 0;
        Slot slot = new Slot(token);
        synchronized (VoiceBridge.class) {
            if (permission != null) return 1;
            permission = slot;
        }
        MAIN.post(() -> {
            try {
                a.getPreferences(0).edit().putBoolean("voice_permission_requested", true).apply();
                a.requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, REQUEST);
            } catch (RuntimeException e) { slot.complete(1, null); }
        });
        await(slot);
        synchronized (VoiceBridge.class) { if (permission == slot) permission = null; }
        return slot.result;
    }
    public static synchronized void permissionResult(int request, int[] results) {
        if (request == REQUEST && permission != null)
            permission.complete(results.length > 0 && results[0] == PackageManager.PERMISSION_GRANTED ? 0 : 1, null);
    }
    public static synchronized int startCapture(Activity a, long token) {
        if (permission(a, 0) != 0) return 2;
        if (capture != null) return 4;
        int size = AudioRecord.getMinBufferSize(16000, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT);
        if (size <= 0) return 3;
        try {
            Slot slot = new Slot(token);
            slot.recorder = new AudioRecord(MediaRecorder.AudioSource.MIC, 16000, AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT, Math.max(size, 4096));
            if (slot.recorder.getState() != AudioRecord.STATE_INITIALIZED) { slot.recorder.release(); return 3; }
            slot.recorder.startRecording();
            capture = slot;
            new Thread(() -> record(slot)).start();
            return 0;
        } catch (RuntimeException e) { return 4; }
    }
    private static void record(Slot slot) {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        byte[] buffer = new byte[4096];
        long start = SystemClock.elapsedRealtime();
        try {
            while (!slot.ending && slot.done.getCount() != 0) {
                if (SystemClock.elapsedRealtime() - start >= 60000) { limit(slot, 2); break; }
                int n = slot.recorder.read(buffer, 0, buffer.length);
                if (n < 0) { slot.complete(4, null); break; }
                if (bytes.size() + n + 44 >= MAX) { limit(slot, 3); break; }
                if (bytes.size() + n >= 1920000) { limit(slot, 2); break; }
                bytes.write(buffer, 0, n);
            }
            if (slot.done.getCount() != 0) {
                if (SystemClock.elapsedRealtime() - start >= 60000 || bytes.size() >= 1920000) limit(slot, 2);
                else if (bytes.size() == 0) slot.complete(1, null);
                else slot.complete(0, wav(bytes.toByteArray()));
            }
        } catch (RuntimeException e) { slot.complete(4, null); }
        finally { try { slot.recorder.stop(); } catch (RuntimeException ignored) { } slot.recorder.release(); }
    }
    private static byte[] wav(byte[] pcm) {
        ByteBuffer b = ByteBuffer.allocate(pcm.length + 44).order(ByteOrder.LITTLE_ENDIAN);
        b.put(new byte[]{'R','I','F','F'}).putInt(pcm.length + 36).put(new byte[]{'W','A','V','E','f','m','t',' '});
        b.putInt(16).putShort((short)1).putShort((short)1).putInt(16000).putInt(32000).putShort((short)2).putShort((short)16);
        b.put(new byte[]{'d','a','t','a'}).putInt(pcm.length).put(pcm); return b.array();
    }
    public static Object[] finishCapture(long token) {
        Slot slot; synchronized (VoiceBridge.class) { slot = capture; }
        if (slot == null || slot.token != token) return new Object[]{1, null};
        slot.ending = true; await(slot);
        synchronized (VoiceBridge.class) { if (capture == slot) capture = null; }
        return outcome(slot);
    }
    public static synchronized int startDictation(Activity a, long token) {
        if (permission(a, 1) != 0) return 2;
        if (dictation != null) return 4;
        if (!dictationAvailable(a)) return 3;
        Slot slot = new Slot(token); slot.startedAt = SystemClock.elapsedRealtime(); dictation = slot;
        MAIN.post(() -> {
            if (slot.done.getCount() == 0) return;
            try {
                slot.recognizer = SpeechRecognizer.createSpeechRecognizer(a);
                slot.recognizer.setRecognitionListener(new RecognitionListener() {
                    public void onReadyForSpeech(Bundle b) { }
                    public void onBeginningOfSpeech() { }
                    public void onRmsChanged(float rms) { }
                    public void onBufferReceived(byte[] b) { }
                    public void onEndOfSpeech() { }
                    public void onEvent(int type, Bundle b) { }
                    public void onError(int error) {
                        synchronized (slot) { if (slot.finalText == null) slot.complete(4, null); }
                        destroy(slot);
                    }
                    public void onPartialResults(Bundle b) { acceptText(slot, b, false); }
                    public void onResults(Bundle b) { acceptText(slot, b, true); destroy(slot); }
                });
                Intent intent = new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH);
                intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM);
                intent.putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true);
                slot.recognizer.startListening(intent);
                MAIN.postDelayed(() -> {
                    synchronized (slot) {
                        if (!slot.ending && slot.done.getCount() != 0) { limit(slot, 2); destroy(slot); }
                    }
                }, Math.max(0, 60000 - (SystemClock.elapsedRealtime() - slot.startedAt)));
            } catch (RuntimeException e) { slot.complete(4, null); destroy(slot); }
        });
        return 0;
    }
    private static void acceptText(Slot slot, Bundle bundle, boolean finished) {
        if (slot.done.getCount() == 0) return;
        ArrayList<String> values = bundle.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION);
        String text = values == null || values.isEmpty() ? "" : values.get(0);
        // Dictation bounds only UTF-8 text buffered by Yach, not recognizer-owned audio.
        if (text.getBytes(StandardCharsets.UTF_8).length >= MAX) { limit(slot, 3); destroy(slot); return; }
        if (finished) {
            synchronized (slot) {
                if (slot.done.getCount() == 0) return;
                slot.finalText = text;
                if (slot.ending) slot.complete(0, text);
            }
        }
    }
    private static void destroy(Slot slot) {
        SpeechRecognizer recognizer = slot.recognizer;
        slot.recognizer = null;
        if (recognizer != null) {
            try { recognizer.cancel(); } catch (RuntimeException ignored) { }
            try { recognizer.destroy(); } catch (RuntimeException ignored) { }
        }
    }
    public static Object[] finishDictation(long token) {
        Slot slot; synchronized (VoiceBridge.class) { slot = dictation; }
        if (slot == null || slot.token != token) return new Object[]{1, null};
        synchronized (slot) {
            if (slot.done.getCount() != 0) {
                if (SystemClock.elapsedRealtime() - slot.startedAt >= 60000) limit(slot, 2);
                else {
                    slot.ending = true;
                    if (slot.finalText != null) slot.complete(0, slot.finalText);
                }
            }
        }
        MAIN.post(() -> {
            if (slot.done.getCount() == 0) destroy(slot);
            else if (slot.recognizer != null) {
                try { slot.recognizer.stopListening(); }
                catch (RuntimeException e) { slot.complete(4, null); destroy(slot); }
            }
        });
        try {
            if (!slot.done.await(DICTATION_FINALIZATION_MS, TimeUnit.MILLISECONDS)) slot.complete(4, null);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            slot.complete(1, null);
        }
        MAIN.post(() -> destroy(slot));
        synchronized (VoiceBridge.class) { if (dictation == slot) dictation = null; }
        return outcome(slot);
    }
    public static synchronized void cancel(long token) {
        if (permission != null && permission.token == token) { permission.complete(1, null); permission = null; }
        if (capture != null && capture.token == token) { capture.complete(1, null); capture.ending = true; capture = null; }
        if (dictation != null && dictation.token == token) {
            Slot slot = dictation; dictation = null; slot.complete(1, null); MAIN.post(() -> destroy(slot));
        }
    }
    private static synchronized void initializeSpeech(Activity a) {
        if (tts != null || ttsInitializing) return;
        ttsInitializing = true;
        MAIN.post(() -> {
            try {
                tts = new TextToSpeech(a.getApplicationContext(), status -> {
                    synchronized (VoiceBridge.class) {
                        ttsInitializing = false;
                        if (status != TextToSpeech.SUCCESS || tts == null) return;
                        if (tts.getVoices() == null) return;
                        for (Voice voice : tts.getVoices()) {
                            if (!voice.isNetworkConnectionRequired() && tts.setVoice(voice) == TextToSpeech.SUCCESS) { localVoice = true; break; }
                        }
                    }
                });
            } catch (RuntimeException e) { synchronized (VoiceBridge.class) { ttsInitializing = false; } }
        });
    }
    public static synchronized boolean speechAvailable(Activity a) { initializeSpeech(a); return localVoice; }
    public static int speak(Activity a, long token, String text) {
        if (!speechAvailable(a)) return 2;
        Slot slot = new Slot(token);
        synchronized (VoiceBridge.class) { if (speech != null) speech.complete(1, null); speech = slot; }
        MAIN.post(() -> {
            if (slot.done.getCount() == 0) return;
            try {
                tts.stop();
                ArrayList<String> chunks = new ArrayList<>();
                int max = TextToSpeech.getMaxSpeechInputLength();
                for (int i = 0; i < text.length();) {
                    int end = Math.min(i + max, text.length());
                    if (end < text.length() && Character.isHighSurrogate(text.charAt(end - 1))) end--;
                    chunks.add(text.substring(i, end)); i = end;
                }
                if (chunks.isEmpty()) { slot.complete(0, null); return; }
                String id = Long.toString(token);
                tts.setOnUtteranceProgressListener(new UtteranceProgressListener() {
                    public void onStart(String utteranceId) { }
                    public void onDone(String utteranceId) { if (utteranceId.equals(id)) slot.complete(0, null); }
                    public void onError(String utteranceId) { if (utteranceId.equals(id) || utteranceId.startsWith(id + ":")) slot.complete(3, null); }
                });
                for (int i = 0; i < chunks.size(); i++) {
                    String chunkId = i == chunks.size() - 1 ? id : id + ":" + i;
                    if (tts.speak(chunks.get(i), i == 0 ? TextToSpeech.QUEUE_FLUSH : TextToSpeech.QUEUE_ADD, null, chunkId) != TextToSpeech.SUCCESS) { slot.complete(3, null); break; }
                }
            } catch (RuntimeException e) { slot.complete(3, null); }
        });
        await(slot);
        synchronized (VoiceBridge.class) { if (speech == slot) speech = null; }
        return slot.result;
    }
    public static synchronized void stopSpeech() {
        if (speech != null) { speech.complete(1, null); speech = null; }
        MAIN.post(() -> { if (tts != null) tts.stop(); });
    }
}
