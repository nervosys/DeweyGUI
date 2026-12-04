// The activity scripts/mobile.py packages a Dewey application in, when it
// finds a JDK to compile this with.
//
// NativeActivity loads the native library and runs android_main; it is all a
// Dewey application needs but one callback. Android hands a running activity
// each new intent through onNewIntent, and NativeActivity drops it: a tap on
// a notification brought the application forward and never told it which,
// and a deep link was lost. This passes the intent to the library, which
// registers deweyIntent when it starts (src/backend/mobile_host.rs,
// android_intents).
package ai.nervosys.dewey;

import android.app.NativeActivity;
import android.content.Intent;

public class DeweyActivity extends NativeActivity {
    private native void deweyIntent(Intent intent);

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        // getIntent() answers with this one from now on, so the library
        // finds it even if it has not registered deweyIntent yet.
        setIntent(intent);
        try {
            deweyIntent(intent);
        } catch (UnsatisfiedLinkError notYet) {
            // Still starting: the library reads getIntent() once it has.
        }
    }
}
