package android.rove.ui

import android.content.Intent
import android.os.Bundle
import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import androidx.appcompat.app.AppCompatActivity
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import android.rove.R
import android.rove.RoveApp
import android.rove.model.Profile

/**
 * Accounts list — same role as desktop Accounts page (list + add + open edit).
 */
class MainActivity : AppCompatActivity() {
    private lateinit var ProfileList: RecyclerView
    private lateinit var EmptyHint: TextView
    private lateinit var Adapter: ProfileAdapter

    override fun onCreate(SavedInstanceState: Bundle?) {
        super.onCreate(SavedInstanceState)
        setContentView(R.layout.activity_main)
        ProfileList = findViewById(R.id.ProfileList)
        EmptyHint = findViewById(R.id.EmptyHint)
        Adapter = ProfileAdapter { Profile ->
            val Next = Intent(this, ProfileEditActivity::class.java)
            Next.putExtra(ProfileEditActivity.ExtraProfileId, Profile.Id)
            startActivity(Next)
        }
        ProfileList.layoutManager = LinearLayoutManager(this)
        ProfileList.adapter = Adapter
        findViewById<View>(R.id.AddProfileButton).setOnClickListener {
            startActivity(Intent(this, ProfileEditActivity::class.java))
        }
    }

    override fun onResume() {
        super.onResume()
        val List = (application as RoveApp).Profiles.ListAll()
        Adapter.Submit(List)
        EmptyHint.visibility = if (List.isEmpty()) View.VISIBLE else View.GONE
    }
}

class ProfileAdapter(
    private val OnClick: (Profile) -> Unit,
) : RecyclerView.Adapter<ProfileAdapter.Holder>() {
    private var Items: List<Profile> = emptyList()

    fun Submit(List: List<Profile>) {
        Items = List
        notifyDataSetChanged()
    }

    override fun onCreateViewHolder(Parent: ViewGroup, ViewType: Int): Holder {
        val Row = LayoutInflater.from(Parent.context).inflate(R.layout.item_profile, Parent, false)
        return Holder(Row)
    }

    override fun onBindViewHolder(Holder: Holder, Position: Int) {
        val Profile = Items[Position]
        Holder.Name.text = Profile.Label()
        val ProxyBit = Profile.Proxy?.takeIf { it.Enabled }?.let {
            " · proxy ${it.Protocol.AsWire()}://${it.Host}:${it.Port}"
        }.orEmpty()
        Holder.Meta.text = "@${Profile.Name.ifBlank { "—" }} · id ${Profile.UserId} · ${Profile.Device}$ProxyBit · ${Profile.Status}"
        Holder.ItemView.setOnClickListener { OnClick(Profile) }
    }

    override fun getItemCount(): Int = Items.size

    class Holder(ItemView: View) : RecyclerView.ViewHolder(ItemView) {
        val Name: TextView = ItemView.findViewById(R.id.ProfileName)
        val Meta: TextView = ItemView.findViewById(R.id.ProfileMeta)
    }
}
