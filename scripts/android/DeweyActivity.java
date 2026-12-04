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
//
// It also carries the two things a dialog on a phone needs and a native
// activity lacks: onActivityResult, where the system's document picker
// answers, and a way to run code on the UI thread, where an AlertDialog has
// to be built. Both report to the library through native methods
// (src/backend/mobile_host/android_dialogs.rs). And
// onRequestPermissionsResult, where the answer to a runtime permission
// request arrives (src/backend/mobile_host/android_permissions.rs).
package ai.nervosys.dewey;

import android.app.AlertDialog;
import android.app.NativeActivity;
import android.content.ActivityNotFoundException;
import android.content.DialogInterface;
import android.content.Intent;
import android.content.pm.PackageManager;

public class DeweyActivity extends NativeActivity {
    private native void deweyIntent(Intent intent);
    private native void deweyActivityResult(int requestCode, int resultCode, Intent data);
    private native void deweyMessageAnswered(int requestCode, boolean ok);
    private native void deweyPermissionResult(int requestCode, boolean granted);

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

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        try {
            deweyActivityResult(requestCode, resultCode, data);
        } catch (UnsatisfiedLinkError notYet) {
            // Nothing in this process asked: the library starts no activity
            // for a result before it has registered the method.
        }
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions,
                                           int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        // Empty when the request was interrupted: not granted.
        boolean granted = grantResults.length > 0
                && grantResults[0] == PackageManager.PERMISSION_GRANTED;
        try {
            deweyPermissionResult(requestCode, granted);
        } catch (UnsatisfiedLinkError notYet) {
            // Nothing in this process asked before the library registered.
        }
    }

    /** Start `intent` for a result, from any thread. */
    public void deweyStartForResult(final Intent intent, final int requestCode) {
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                try {
                    startActivityForResult(intent, requestCode);
                } catch (ActivityNotFoundException none) {
                    deweyActivityResult(requestCode, RESULT_CANCELED, null);
                }
            }
        });
    }

    /**
     * Show a message with OK, and Cancel if `cancel`, from any thread. The
     * answer is OK only for the OK button: Cancel, Back and a tap outside
     * are not.
     */
    public void deweyShowMessage(final String title, final String message,
                                 final boolean cancel, final int requestCode) {
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                AlertDialog.Builder builder = new AlertDialog.Builder(DeweyActivity.this)
                        .setTitle(title)
                        .setMessage(message)
                        .setPositiveButton(android.R.string.ok, new DialogInterface.OnClickListener() {
                            @Override
                            public void onClick(DialogInterface dialog, int which) {
                                deweyMessageAnswered(requestCode, true);
                            }
                        })
                        .setOnCancelListener(new DialogInterface.OnCancelListener() {
                            @Override
                            public void onCancel(DialogInterface dialog) {
                                deweyMessageAnswered(requestCode, false);
                            }
                        });
                if (cancel) {
                    builder.setNegativeButton(android.R.string.cancel, new DialogInterface.OnClickListener() {
                        @Override
                        public void onClick(DialogInterface dialog, int which) {
                            deweyMessageAnswered(requestCode, false);
                        }
                    });
                }
                builder.show();
            }
        });
    }
}
