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

class MainActivity : AppCompatActivity() {
    private lateinit var ProfileList: RecyclerView
    private lateinit var Adapter: ProfileAdapter

    override fun onCreate(SavedInstanceState: Bundle?) {
        super.onCreate(SavedInstanceState)
        setContentView(R.layout.activity_main)
        ProfileList = findViewById(R.id.ProfileList)
        Adapter = ProfileAdapter { Profile ->
            val Intent = Intent(this, ProfileEditActivity::class.java)
            Intent.putExtra(ProfileEditActivity.ExtraProfileId, Profile.Id)
            startActivity(Intent)
        }
        ProfileList.layoutManager = LinearLayoutManager(this)
        ProfileList.adapter = Adapter
        findViewById<View>(R.id.AddProfileButton).setOnClickListener {
            startActivity(Intent(this, ProfileEditActivity::class.java))
        }
    }

    override fun onResume() {
        super.onResume()
        val Store = (application as RoveApp).Profiles
        Adapter.Submit(Store.ListAll())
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
        val View = LayoutInflater.from(Parent.context).inflate(R.layout.item_profile, Parent, false)
        return Holder(View)
    }

    override fun onBindViewHolder(Holder: Holder, Position: Int) {
        val Profile = Items[Position]
        Holder.Label.text = Profile.Label()
        Holder.Meta.text = "@${Profile.Name} · ${Profile.UserId} · ${Profile.Status} · ${Profile.Device}"
        val Proxy = Profile.Proxy
        if (Proxy != null && Proxy.Enabled) {
            Holder.ProxyBadge.visibility = View.VISIBLE
            Holder.ProxyBadge.text = "proxy · ${Proxy.Protocol.AsWire()}://${Proxy.Host}:${Proxy.Port}"
        } else {
            Holder.ProxyBadge.visibility = View.GONE
        }
        Holder.itemView.setOnClickListener { OnClick(Profile) }
    }

    override fun getItemCount(): Int = Items.size

    class Holder(ItemView: View) : RecyclerView.ViewHolder(ItemView) {
        val Label: TextView = ItemView.findViewById(R.id.ProfileLabel)
        val Meta: TextView = ItemView.findViewById(R.id.ProfileMeta)
        val ProxyBadge: TextView = ItemView.findViewById(R.id.ProfileProxyBadge)
    }
}
