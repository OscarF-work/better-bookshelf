package app.library.audiobook

import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import androidx.annotation.OptIn
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.DefaultMediaNotificationProvider
import androidx.media3.session.MediaButtonReceiver

/**
 * Where Android sends the play button of a headset once the service is gone.
 * Media3 finds this class through the manifest, and starts AudiobookService
 * from it.
 *
 * Runs in the service's process, which is the one that may read LastBook.
 */
@OptIn(UnstableApi::class)
class ResumeReceiver : MediaButtonReceiver() {
    /** A service started for nothing would have to put up a notification first, or crash. */
    override fun shouldStartForegroundService(context: Context, intent: Intent): Boolean {
        if (LastBook.of(context).find() != null) return true
        context.getSystemService(NotificationManager::class.java)
            .cancel(DefaultMediaNotificationProvider.DEFAULT_NOTIFICATION_ID)
        return false
    }
}
