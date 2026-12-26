package org.libsdl.app;

import android.app.Activity;
import android.os.Bundle;
import android.view.Window;
import android.view.WindowManager;

/**
 * Minimal SDL2 activity. SDL2's native code handles all the heavy lifting;
 * this class only manages the Android activity lifecycle.
 */
public class SDLActivity extends Activity {
    protected static final String TAG = "SDL";

    // Load the SDL2 library and the app's native code
    static {
        System.loadLibrary("SDL2");
        System.loadLibrary("sdl2htmlmaniac");
    }

    // Call the native main function
    public native void nativeInit(Object activity);

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        requestWindowFeature(Window.FEATURE_NO_TITLE);
        getWindow().setFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN,
                             WindowManager.LayoutParams.FLAG_FULLSCREEN);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
    }

    @Override
    protected void onStart() {
        super.onStart();
        nativeInit(this);
    }

    @Override
    protected void onPause() {
        super.onPause();
    }

    @Override
    protected void onResume() {
        super.onResume();
    }

    @Override
    protected void onStop() {
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        super.onDestroy();
    }
}
