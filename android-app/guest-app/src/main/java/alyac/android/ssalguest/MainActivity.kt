package alyac.android.ssalguest

import android.companion.AssociationInfo
import android.companion.AssociationRequest
import android.companion.CompanionDeviceManager
import android.content.IntentSender
import android.os.Bundle
import android.os.ResultReceiver
import android.util.Log
import android.widget.Button
import androidx.activity.result.IntentSenderRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity

class MainActivity : AppCompatActivity() {
    private var pending = false
    private lateinit var connect: Button
    private val approval = registerForActivityResult(
        ActivityResultContracts.StartIntentSenderForResult()
    ) {
        if (pending) finishAssociation(streamingAssociation()?.id ?: -1)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        connect = Button(this).apply {
            text = getString(R.string.connect_streaming)
            setOnClickListener { connect() }
        }
        setContentView(connect)
        pending = savedInstanceState?.getBoolean("pending") == true
        connect.isEnabled = !pending
        if (savedInstanceState == null && intent.hasExtra("approval")) connect()
    }

    override fun onSaveInstanceState(outState: Bundle) {
        outState.putBoolean("pending", pending)
        super.onSaveInstanceState(outState)
    }

    private fun connect() {
        streamingAssociation()?.let { finishAssociation(it.id); return }
        pending = true
        connect.isEnabled = false
        try {
            val request = AssociationRequest.Builder()
                .setSelfManaged(true)
                .setDisplayName(getString(R.string.app_name))
                .setDeviceProfile(AssociationRequest.DEVICE_PROFILE_APP_STREAMING)
                .build()
            getSystemService(CompanionDeviceManager::class.java).associate(
                request, mainExecutor, object : CompanionDeviceManager.Callback() {
                    override fun onAssociationPending(sender: IntentSender) {
                        approval.launch(IntentSenderRequest.Builder(sender).build())
                    }

                    override fun onAssociationCreated(association: AssociationInfo) {
                        finishAssociation(association.id)
                    }

                    override fun onFailure(error: CharSequence?) {
                        Log.w("SsalGuest", "CDM association failed: $error")
                        finishAssociation(-1)
                    }
                }
            )
        } catch (error: RuntimeException) {
            Log.e("SsalGuest", "CDM request failed", error)
            finishAssociation(-1)
        }
    }

    private fun finishAssociation(id: Int) {
        pending = false
        connect.isEnabled = true
        connect.text = getString(if (id > 0) R.string.streaming_connected else R.string.connect_streaming)
        val receiver = intent.getParcelableExtra("approval", ResultReceiver::class.java)
        intent.removeExtra("approval")
        receiver?.send(id, null)
        if (id > 0 && receiver != null) finish()
    }
}
