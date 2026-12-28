import { useEffect, useState } from 'react'
import { apiService } from '../services/api'
import Toolbar from '../components/Toolbar'
import './SettingsPage.css'

interface SettingsPageProps {
  onBackHome: () => void
  onOpenTaxonomy: () => void
}

const SettingsPage = ({ onBackHome, onOpenTaxonomy }: SettingsPageProps) => {
  const [indexPath, setIndexPath] = useState('Loading…')
  useEffect(() => {
    apiService.checkStatus().then(status => setIndexPath(status.index_path))
      .catch(() => setIndexPath('Index path unavailable'))
  }, [])

  return (
    <main className="settings-page">
      <Toolbar
        aria-label="Settings toolbar"
        left={(
          <button type="button" onClick={onBackHome} aria-label="Go home">
            Home
          </button>
        )}
      />

      <section className="settings-page-body" aria-label="Settings">
        <div className="settings-page-heading">
          <p>Settings</p>
          <h1>App configuration</h1>
        </div>

        <div className="settings-page-card">
          <span>Journal index</span>
          <code style={{ overflowWrap: 'anywhere', userSelect: 'text' }}>{indexPath}</code>
        </div>

        <button
          type="button"
          className="settings-page-card"
          onClick={onOpenTaxonomy}
          aria-label="Open Taxonomy Management"
        >
          <span>Taxonomy Management</span>
          <small>Manage canonical tags, hierarchy, descriptions, and colors.</small>
        </button>
      </section>
    </main>
  )
}

export default SettingsPage
