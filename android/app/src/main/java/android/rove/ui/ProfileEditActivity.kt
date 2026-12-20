package android.rove.ui

import android.os.Bundle
import android.widget.ArrayAdapter
import android.widget.Spinner
import android.widget.Toast
import androidx.appcompat.app.AppCompatActivity
import com.google.android.material.button.MaterialButton
import com.google.android.material.checkbox.MaterialCheckBox
import com.google.android.material.materialswitch.MaterialSwitch
import com.google.android.material.textfield.TextInputEditText
import android.rove.R
import android.rove.RoveApp
import android.rove.model.Profile
import android.rove.model.ProxyConfig
import android.rove.model.ProxyProtocol

class ProfileEditActivity : AppCompatActivity() {
    companion object {
        const val ExtraProfileId = "profile_id"
    }

    private var ExistingId: String? = null

    override fun onCreate(SavedInstanceState: Bundle?) {
        super.onCreate(SavedInstanceState)
        setContentView(R.layout.activity_profile_edit)

        val DisplayNameInput = findViewById<TextInputEditText>(R.id.DisplayNameInput)
        val AliasInput = findViewById<TextInputEditText>(R.id.AliasInput)
        val CookieInput = findViewById<TextInputEditText>(R.id.CookieInput)
        val DeviceSpinner = findViewById<Spinner>(R.id.DeviceSpinner)
        val Devices = resources.getStringArray(R.array.device_options)
        DeviceSpinner.adapter = ArrayAdapter(this, android.R.layout.simple_spinner_dropdown_item, Devices)
        val ProxyEnabledSwitch = findViewById<MaterialSwitch>(R.id.ProxyEnabledSwitch)
        val ProxyProtocolSpinner = findViewById<Spinner>(R.id.ProxyProtocolSpinner)
        val ProxyHostInput = findViewById<TextInputEditText>(R.id.ProxyHostInput)
        val ProxyPortInput = findViewById<TextInputEditText>(R.id.ProxyPortInput)
        val ProxyUsernameInput = findViewById<TextInputEditText>(R.id.ProxyUsernameInput)
        val ProxyPasswordInput = findViewById<TextInputEditText>(R.id.ProxyPasswordInput)
        val ProxyPathInput = findViewById<TextInputEditText>(R.id.ProxyPathInput)
        val ProxyRemoteDnsCheck = findViewById<MaterialCheckBox>(R.id.ProxyRemoteDnsCheck)
        val SaveButton = findViewById<MaterialButton>(R.id.SaveButton)

        val Protocols = resources.getStringArray(R.array.proxy_protocols)
        ProxyProtocolSpinner.adapter = ArrayAdapter(this, android.R.layout.simple_spinner_dropdown_item, Protocols)

        ExistingId = intent.getStringExtra(ExtraProfileId)
        val Store = (application as RoveApp).Profiles
        ExistingId?.let { Id ->
            Store.Get(Id)?.let { Profile ->
                DisplayNameInput.setText(Profile.DisplayName)
                AliasInput.setText(Profile.Alias)
                CookieInput.setText(Profile.Cookie)
                val DevIdx = Devices.indexOf(Profile.Device).coerceAtLeast(0)
                DeviceSpinner.setSelection(DevIdx)
                val Proxy = Profile.Proxy
                if (Proxy != null) {
                    ProxyEnabledSwitch.isChecked = Proxy.Enabled
                    val Index = Protocols.indexOf(Proxy.Protocol.AsWire()).coerceAtLeast(0)
                    ProxyProtocolSpinner.setSelection(Index)
                    ProxyHostInput.setText(Proxy.Host)
                    ProxyPortInput.setText(if (Proxy.Port > 0) Proxy.Port.toString() else "8080")
                    ProxyUsernameInput.setText(Proxy.Username)
                    ProxyPasswordInput.setText(Proxy.Password)
                    ProxyPathInput.setText(Proxy.Path)
                    ProxyRemoteDnsCheck.isChecked = Proxy.RemoteDns
                }
            }
        }

        SaveButton.setOnClickListener {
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
                    DisplayName = DisplayNameInput.text?.toString().orEmpty(),
                    Alias = AliasInput.text?.toString().orEmpty(),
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
