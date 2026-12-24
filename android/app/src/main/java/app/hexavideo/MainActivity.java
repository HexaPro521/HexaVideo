package app.hexavideo;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ContentValues;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.provider.MediaStore;
import android.util.Base64;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.webkit.JavascriptInterface;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.Map;
import java.util.Objects;

/**
 * Shows the editor (web/dist, packed into the app) and connects it to the
 * system: choosing files, saving to the gallery and the back button.
 */
public class MainActivity extends Activity {
    /** A reserved address: requests to it are answered from the app's assets. */
    private static final String HOST = "appassets.androidplatform.net";
    private static final Map<String, String> TYPES = Map.of(
            "html", "text/html", "js", "text/javascript", "wasm", "application/wasm", "svg", "image/svg+xml",
            "png", "image/png", "webmanifest", "application/manifest+json", "txt", "text/plain");
    private static final int PICK = 1;

    private FrameLayout root;
    private WebView web;
    private ValueCallback<Uri[]> picking;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        root = new FrameLayout(this);
        root.setBackgroundResource(R.color.panel);
        root.setOnApplyWindowInsetsListener((v, in) -> {
            if (Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets i = in.getInsets(
                        WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
                v.setPadding(i.left, i.top, i.right, i.bottom);
            } else {
                v.setPadding(in.getSystemWindowInsetLeft(), in.getSystemWindowInsetTop(),
                        in.getSystemWindowInsetRight(), in.getSystemWindowInsetBottom());
            }
            // Used up here, or the page would add the same margins again.
            return Build.VERSION.SDK_INT >= 30 ? WindowInsets.CONSUMED : in.consumeSystemWindowInsets();
        });
        setContentView(root);
        if (Build.VERSION.SDK_INT >= 33) {
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(0, this::back);
        }
        if ((getApplicationInfo().flags & ApplicationInfo.FLAG_DEBUGGABLE) != 0) {
            WebView.setWebContentsDebuggingEnabled(true);
        }
        load();
    }

    private void load() {
        root.removeAllViews();
        web = new WebView(this);
        web.setBackgroundColor(getColor(R.color.panel));
        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setMediaPlaybackRequiresUserGesture(false);
        s.setAllowFileAccess(false);
        s.setAllowContentAccess(false);
        s.setTextZoom(100);
        web.setWebViewClient(new Client());
        web.setWebChromeClient(new Chooser());
        web.addJavascriptInterface(new Bridge(), "HexaAndroid");
        root.addView(web);
        web.loadUrl("https://" + HOST + "/index.html");
    }

    private void back() {
        web.evaluateJavascript("globalThis.hexaBack ? (hexaBack(), 1) : 0", r -> {
            if (!"1".equals(r)) moveTaskToBack(true);
        });
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        back(); // before Android 13
    }

    private class Client extends WebViewClient {
        @Override
        public WebResourceResponse shouldInterceptRequest(WebView v, WebResourceRequest q) {
            Uri u = q.getUrl();
            if (!HOST.equals(u.getHost())) return null;
            String name = Objects.toString(u.getPath(), "/").substring(1);
            if (name.isEmpty()) name = "index.html";
            String type = TYPES.getOrDefault(name.substring(name.lastIndexOf('.') + 1), "application/octet-stream");
            try {
                String charset = type.startsWith("text/") ? "utf-8" : null;
                return new WebResourceResponse(type, charset, getAssets().open(name));
            } catch (IOException e) {
                return new WebResourceResponse("text/plain", "utf-8", 404, "Not Found", Map.of(),
                        new ByteArrayInputStream(new byte[0]));
            }
        }

        /** The app shows nothing but itself. */
        @Override
        public boolean shouldOverrideUrlLoading(WebView v, WebResourceRequest q) {
            return !HOST.equals(q.getUrl().getHost());
        }

        /** The system took the memory back. The editor restores its backup. */
        @Override
        public boolean onRenderProcessGone(WebView v, RenderProcessGoneDetail d) {
            root.removeView(v);
            v.destroy();
            if (picking != null) picking = null;
            load();
            return true;
        }
    }

    private class Chooser extends WebChromeClient {
        @Override
        public boolean onShowFileChooser(WebView v, ValueCallback<Uri[]> done, FileChooserParams p) {
            if (picking != null) picking.onReceiveValue(null);
            picking = done;
            ArrayList<String> types = new ArrayList<>();
            for (String t : p.getAcceptTypes()) if (t.contains("/")) types.add(t);
            Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            i.addCategory(Intent.CATEGORY_OPENABLE);
            i.setType("*/*");
            if (!types.isEmpty()) i.putExtra(Intent.EXTRA_MIME_TYPES, types.toArray(new String[0]));
            i.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, p.getMode() == FileChooserParams.MODE_OPEN_MULTIPLE);
            try {
                startActivityForResult(i, PICK);
            } catch (ActivityNotFoundException e) {
                picking = null;
                return false;
            }
            return true;
        }
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != PICK || picking == null) return;
        ArrayList<Uri> uris = new ArrayList<>();
        if (result == RESULT_OK && data != null) {
            ClipData c = data.getClipData();
            if (c != null) for (int i = 0; i < c.getItemCount(); i++) uris.add(c.getItemAt(i).getUri());
            else if (data.getData() != null) uris.add(data.getData());
        }
        picking.onReceiveValue(uris.isEmpty() ? null : uris.toArray(new Uri[0]));
        picking = null;
    }

    /** Called by the page (web/src/main.js), on a thread of its own. */
    private class Bridge {
        private Uri file;
        private OutputStream out;

        @JavascriptInterface
        public boolean saveStart(String name, String type) {
            Uri table;
            String dir;
            if (type.startsWith("video/")) {
                table = MediaStore.Video.Media.EXTERNAL_CONTENT_URI;
                dir = Environment.DIRECTORY_MOVIES;
            } else if (type.startsWith("audio/")) {
                table = MediaStore.Audio.Media.EXTERNAL_CONTENT_URI;
                dir = Environment.DIRECTORY_MUSIC;
            } else if (type.startsWith("image/")) {
                table = MediaStore.Images.Media.EXTERNAL_CONTENT_URI;
                dir = Environment.DIRECTORY_PICTURES;
            } else {
                table = MediaStore.Downloads.EXTERNAL_CONTENT_URI;
                dir = Environment.DIRECTORY_DOWNLOADS;
            }
            ContentValues v = new ContentValues();
            v.put(MediaStore.MediaColumns.DISPLAY_NAME, name);
            v.put(MediaStore.MediaColumns.MIME_TYPE, type);
            v.put(MediaStore.MediaColumns.RELATIVE_PATH, dir + "/HexaVideo");
            v.put(MediaStore.MediaColumns.IS_PENDING, 1);
            try {
                file = getContentResolver().insert(table, v);
                out = file == null ? null : getContentResolver().openOutputStream(file);
                return out != null;
            } catch (IOException | RuntimeException e) {
                return discard();
            }
        }

        @JavascriptInterface
        public boolean saveChunk(String base64) {
            try {
                out.write(Base64.decode(base64, Base64.DEFAULT));
                return true;
            } catch (IOException | RuntimeException e) {
                return discard();
            }
        }

        @JavascriptInterface
        public boolean saveEnd() {
            try {
                out.close();
                ContentValues v = new ContentValues();
                v.put(MediaStore.MediaColumns.IS_PENDING, 0);
                return getContentResolver().update(file, v, null, null) == 1;
            } catch (IOException | RuntimeException e) {
                return discard();
            }
        }

        private boolean discard() {
            if (file != null) getContentResolver().delete(file, null, null);
            file = null;
            return false;
        }

        @JavascriptInterface
        public void keepAwake(boolean on) {
            int f = WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON;
            runOnUiThread(() -> {
                if (on) getWindow().addFlags(f);
                else getWindow().clearFlags(f);
            });
        }

        @JavascriptInterface
        public void fullscreen(boolean on) {
            runOnUiThread(() -> {
                if (Build.VERSION.SDK_INT >= 30) {
                    WindowInsetsController c = getWindow().getInsetsController();
                    if (c == null) return;
                    c.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                    if (on) c.hide(WindowInsets.Type.systemBars());
                    else c.show(WindowInsets.Type.systemBars());
                } else {
                    getWindow().getDecorView().setSystemUiVisibility(on
                            ? View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                                    | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                            : 0);
                }
            });
        }

        @JavascriptInterface
        public void leave() {
            runOnUiThread(() -> moveTaskToBack(true));
        }
    }
}
