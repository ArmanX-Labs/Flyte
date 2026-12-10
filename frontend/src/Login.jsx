import React, { useState } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { 
  getServerUrl, 
  setServerUrl, 
  sendAuthCode, 
  signIn, 
  checkPassword, 
  isCapacitor, 
  isTauri 
} from './api';
import './Login.css';

const Login = ({ onLoginSuccess }) => {
  const [step, setStep] = useState(1); // 1: phone, 2: code, 3: password
  const [phone, setPhone] = useState('');
  const [code, setCode] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(false);
  const isMobile = isCapacitor();
  const currentServer = getServerUrl();
  const [showServerConfig, setShowServerConfig] = useState(isMobile && !currentServer);
  const [customServer, setCustomServer] = useState(currentServer || '');
  const [serverSavedMsg, setServerSavedMsg] = useState('');

  const handleSaveServer = () => {
    if (!customServer.trim()) {
      setServerUrl('');
      setCustomServer(getServerUrl());
      setServerSavedMsg('Reset to default');
    } else {
      setServerUrl(customServer);
      setCustomServer(getServerUrl());
      setServerSavedMsg('Server URL saved!');
    }
    setTimeout(() => setServerSavedMsg(''), 2500);
  };

  const validateServer = () => {
    if (isMobile && !getServerUrl()) {
      setError('Please configure and save your Space Server URL below before signing in.');
      setShowServerConfig(true);
      return false;
    }
    return true;
  };

  const handleSendCode = async (e) => {
    e.preventDefault();
    setError('');
    if (!validateServer()) return;

    setLoading(true);
    try {
      const data = await sendAuthCode(phone);
      if (data && data.token) {
        localStorage.setItem('space_token', data.token);
        localStorage.setItem('flyte_token', data.token);
        localStorage.setItem('mycloud_token', data.token);
        onLoginSuccess();
      } else {
        setStep(2);
      }
    } catch (err) {
      setError(err.message || String(err));
    }
    setLoading(false);
  };

  const handleSignIn = async (e) => {
    e.preventDefault();
    setError('');
    setLoading(true);
    try {
      const tokenOrNull = await signIn(phone, code);
      if (tokenOrNull === null) {
        setStep(3);
      } else {
        localStorage.setItem('space_token', tokenOrNull);
        localStorage.setItem('flyte_token', tokenOrNull);
        localStorage.setItem('mycloud_token', tokenOrNull);
        onLoginSuccess();
      }
    } catch (err) {
      setError(err.message || String(err));
    }
    setLoading(false);
  };

  const handlePassword = async (e) => {
    e.preventDefault();
    setError('');
    setLoading(true);
    try {
      const token = await checkPassword(phone, password);
      localStorage.setItem('space_token', token);
      localStorage.setItem('flyte_token', token);
      localStorage.setItem('mycloud_token', token);
      onLoginSuccess();
    } catch (err) {
      setError(err.message || String(err));
    }
    setLoading(false);
  };

  return (
    <div className="login-container">
      <motion.div
        className="login-card"
        initial={{ opacity: 0, y: 14, scale: 0.98 }}
        animate={{ opacity: 1, y: 0, scale: 1 }}
        transition={{ duration: 0.35, ease: [0.16, 1, 0.3, 1] }}
      >
        <div className="login-brand-icon">
          <img src="/logo-256.png" alt="Space" />
        </div>
        <h2>Space</h2>
        <p>Sign in with Telegram to access your personal cloud.</p>
        
        <AnimatePresence mode="wait">
          {error && (
            <motion.div
              key="login-error"
              className="error-msg"
              initial={{ opacity: 0, y: -6 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: -6 }}
              transition={{ duration: 0.2 }}
            >
              {error}
            </motion.div>
          )}
        </AnimatePresence>

        <AnimatePresence mode="wait">
          {step === 1 && (
            <motion.form
              key="step-phone"
              onSubmit={handleSendCode}
              initial={{ opacity: 0, x: -8 }}
              animate={{ opacity: 1, x: 0 }}
              exit={{ opacity: 0, x: 8 }}
              transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
            >
              <div className="input-group">
                <label>Phone Number</label>
                <input 
                  type="text" 
                  placeholder="+1 234 567 8900" 
                  value={phone} 
                  onChange={e => setPhone(e.target.value)} 
                  required 
                />
              </div>
              <button type="submit" disabled={loading} className="btn-primary">
                {loading ? 'Sending code...' : 'Continue'}
              </button>
            </motion.form>
          )}

          {step === 2 && (
            <motion.form
              key="step-code"
              onSubmit={handleSignIn}
              initial={{ opacity: 0, x: 10 }}
              animate={{ opacity: 1, x: 0 }}
              exit={{ opacity: 0, x: -10 }}
              transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
            >
              <div className="input-group">
                <label>Telegram Verification Code</label>
                <input 
                  type="text" 
                  placeholder="12345" 
                  value={code} 
                  onChange={e => setCode(e.target.value)} 
                  autoFocus
                  required 
                />
              </div>
              <button type="submit" disabled={loading} className="btn-primary">
                {loading ? 'Signing in...' : 'Sign In'}
              </button>
            </motion.form>
          )}

          {step === 3 && (
            <motion.form
              key="step-password"
              onSubmit={handlePassword}
              initial={{ opacity: 0, x: 10 }}
              animate={{ opacity: 1, x: 0 }}
              exit={{ opacity: 0, x: -10 }}
              transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
            >
              <div className="input-group">
                <label>2FA Password</label>
                <input 
                  type="password" 
                  placeholder="Enter your password" 
                  value={password} 
                  onChange={e => setPassword(e.target.value)} 
                  autoFocus
                  required 
                />
              </div>
              <button type="submit" disabled={loading} className="btn-primary">
                {loading ? 'Verifying...' : 'Verify Password'}
              </button>
            </motion.form>
          )}
        </AnimatePresence>

        {/* Server URL Settings */}
        <div className="server-config-section">
          <button
            type="button"
            className="server-config-toggle"
            onClick={() => setShowServerConfig(!showServerConfig)}
          >
            <span>{showServerConfig ? 'Hide Server URL' : 'Server Configuration'}</span>
            {getServerUrl() && <span style={{ color: 'var(--success)', fontSize: '0.65rem' }}>●</span>}
          </button>

          <AnimatePresence>
            {showServerConfig && (
              <motion.div
                className="server-config-panel"
                initial={{ opacity: 0, height: 0, marginTop: 0 }}
                animate={{ opacity: 1, height: 'auto', marginTop: 12 }}
                exit={{ opacity: 0, height: 0, marginTop: 0 }}
                transition={{ duration: 0.22, ease: [0.16, 1, 0.3, 1] }}
                style={{ overflow: 'hidden' }}
              >
                <div className="server-config-hint">
                  {isMobile
                    ? 'Space Server URL (default: https://space.armanx.online):'
                    : isTauri()
                      ? 'Desktop runs locally and syncs automatically via Telegram.'
                      : 'Server URL (defaults to current host):'}
                </div>
                <div className="server-config-row">
                  <input
                    type="text"
                    placeholder={isTauri() ? 'http://127.0.0.1:3000' : 'https://space.armanx.online'}
                    value={customServer}
                    onChange={e => setCustomServer(e.target.value)}
                  />
                  <button
                    type="button"
                    className="server-config-save"
                    onClick={handleSaveServer}
                  >
                    Save
                  </button>
                </div>
                {serverSavedMsg && (
                  <div className="server-config-saved">
                    {serverSavedMsg}
                  </div>
                )}
              </motion.div>
            )}
          </AnimatePresence>
        </div>
      </motion.div>
    </div>
  );
};

export default Login;
