package android.rove.ui

import android.os.Bundle
import android.widget.ArrayAdapter
import android.widget.EditText
import android.widget.Spinner
import android.widget.TextView
import android.widget.Toast
import androidx.appcompat.app.AppCompatActivity
import com.google.android.material.button.MaterialButton
import com.google.android.material.checkbox.MaterialCheckBox
import com.google.android.material.materialswitch.MaterialSwitch
import android.rove.R
import android.rove.RoveApp
import android.rove.model.Profile
import android.rove.model.ProxyConfig
import android.rove.model.ProxyProtocol
import android.rove.store.ProfileStore

/**
 * Create / edit account — mirrors desktop EditAccounts fields, with Device
 * and optional per-profile Proxy as targeted additions.
 */
class ProfileEditActivity : AppCompatActivity() {
    companion object {
        const val ExtraProfileId = "profile_id"
    }

    override fun onCreate(SavedInstanceState: Bundle?) {
        super.onCreate(SavedInstanceState)
        setContentView(R.layout.activity_profile_edit)

        val Store: ProfileStore = (application as RoveApp).Profiles
        val ExistingId = intent.getStringExtra(ExtraProfileId)
        val Title = findViewById<TextView>(R.id.EditTitle)
        Title.text = if (ExistingId == null) "Add account" else "Edit account"

        val AliasInput = findViewById<EditText>(R.id.AliasInput)
        val NoteInput = findViewById<EditText>(R.id.NoteInput)
        val CookieInput = findViewById<EditText>(R.id.CookieInput)
        val DeviceSpinner = findViewById<Spinner>(R.id.DeviceSpinner)
        val Devices = resources.getStringArray(R.array.device_options)
        DeviceSpinner.adapter = ArrayAdapter(this, android.R.layout.simple_spinner_dropdown_item, Devices)

        val ProxyEnabledSwitch = findViewById<MaterialSwitch>(R.id.ProxyEnabledSwitch)
        val ProxyProtocolSpinner = findViewById<Spinner>(R.id.ProxyProtocolSpinner)
        val Protocols = resources.getStringArray(R.array.proxy_protocols)
        ProxyProtocolSpinner.adapter = ArrayAdapter(this, android.R.layout.simple_spinner_dropdown_item, Protocols)
        val ProxyHostInput = findViewById<EditText>(R.id.ProxyHostInput)
        val ProxyPortInput = findViewById<EditText>(R.id.ProxyPortInput)
        val ProxyUsernameInput = findViewById<EditText>(R.id.ProxyUsernameInput)
        val ProxyPasswordInput = findViewById<EditText>(R.id.ProxyPasswordInput)
        val ProxyPathInput = findViewById<EditText>(R.id.ProxyPathInput)
        val ProxyRemoteDnsCheck = findViewById<MaterialCheckBox>(R.id.ProxyRemoteDnsCheck)

        ExistingId?.let { Id ->
            Store.Get(Id)?.let { Profile ->
                AliasInput.setText(Profile.Alias)
                NoteInput.setText(Profile.Note)
                CookieInput.setText(Profile.Cookie)
                DeviceSpinner.setSelection(Devices.indexOf(Profile.Device).coerceAtLeast(0))
                Profile.Proxy?.let { Proxy ->
                    ProxyEnabledSwitch.isChecked = Proxy.Enabled
                    ProxyProtocolSpinner.setSelection(Protocols.indexOf(Proxy.Protocol.AsWire()).coerceAtLeast(0))
                    ProxyHostInput.setText(Proxy.Host)
                    ProxyPortInput.setText(Proxy.Port.toString())
                    ProxyUsernameInput.setText(Proxy.Username)
                    ProxyPasswordInput.setText(Proxy.Password)
                    ProxyPathInput.setText(Proxy.Path)
                    ProxyRemoteDnsCheck.isChecked = Proxy.RemoteDns
                }
            }
        }

        findViewById<MaterialButton>(R.id.SaveButton).setOnClickListener {
            try {
                val Protocol = ProxyProtocol.FromWire(ProxyProtocolSpinner.selectedItem as String)
                val Port = ProxyPortInput.text?.toString()?.toIntOrNull() ?: 0
                val Proxy = ProxyConfig(
                    Enabled = ProxyEnabledSwitch.isChecked,
                    Protocol = Protocol,
                    Host = ProxyHostInput.text?.toString()?.trim().orEmpty(),
                    Port = Port,
                    Username = ProxyUsernameInput.text?.toString().orEmpty(),
                    Password = ProxyPasswordInput.text?.toString().orEmpty(),
                    Path = ProxyPathInput.text?.toString().orEmpty(),
                    RemoteDns = ProxyRemoteDnsCheck.isChecked,
                )
                if (Proxy.Enabled) Proxy.Validate()

                val Previous = ExistingId?.let { Store.Get(it) }
                val Profile = Profile(
                    Id = Previous?.Id ?: java.util.UUID.randomUUID().toString().replace("-", ""),
                    UserId = Previous?.UserId ?: 0,
                    Name = Previous?.Name.orEmpty(),
                    DisplayName = Previous?.DisplayName.orEmpty(),
                    Alias = AliasInput.text?.toString().orEmpty(),
                    Note = NoteInput.text?.toString().orEmpty(),
                    Cookie = CookieInput.text?.toString().orEmpty(),
                    Device = DeviceSpinner.selectedItem as String,
                    Proxy = if (Proxy.Enabled || Proxy.Host.isNotBlank()) Proxy else null,
                    Status = Previous?.Status ?: "unchecked",
                )
                Store.Upsert(Profile)
                finish()
            } catch (Error: Exception) {
                Toast.makeText(this, Error.message ?: "Could not save", Toast.LENGTH_LONG).show()
            }
        }
    }
}
