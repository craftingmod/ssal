package alyac.android.ssalsurface

import android.content.Intent
import android.graphics.Color
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.navigationevent.compose.LocalNavigationEventDispatcherOwner
import androidx.navigationevent.compose.rememberNavigationEventDispatcherOwner
import alyac.android.ssalsurface.ui.components.InitialPermissionDialog
import alyac.android.ssalsurface.ui.components.InitialPermissionPreferences
import alyac.android.ssalsurface.ui.components.ModuleCheckIssue
import alyac.android.ssalsurface.ui.components.ModuleInstallDialog
import alyac.android.ssalsurface.ui.components.exportSsalModuleZip
import alyac.android.ssalsurface.ui.components.missingStartupPermissions
import alyac.android.ssalsurface.ui.components.parseSsalVersionNumber
import alyac.android.ssalsurface.ui.apps.AppsScreen
import alyac.android.ssalsurface.ui.home.HomeScreen
import alyac.android.ssalsurface.ui.images.AddImageScreen
import alyac.android.ssalsurface.ui.images.ImageDetailScreen
import alyac.android.ssalsurface.ui.images.ImagesScreen
import alyac.android.ssalsurface.ui.navigation.AdaptiveManagerShell
import alyac.android.ssalsurface.ui.navigation.DetailRoute
import alyac.android.ssalsurface.ui.navigation.ManagerDestination
import alyac.android.ssalsurface.ui.profiles.CreateProfileDialog
import alyac.android.ssalsurface.ui.profiles.ProfileDetailScreen
import alyac.android.ssalsurface.ui.profiles.ProfilesScreen
import alyac.android.ssalsurface.ui.sections.AboutScreen
import alyac.android.ssalsurface.ui.sections.DiagnosticsScreen
import alyac.android.ssalsurface.ui.sections.SettingsScreen
import alyac.android.ssalsurface.ui.sections.StorageScreen
import alyac.android.ssalsurface.ui.theme.AppThemeConfig
import alyac.android.ssalsurface.ui.theme.ThemeAppearance
import alyac.android.ssalsurface.ui.theme.ThemePreferences
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import top.yukonga.miuix.kmp.theme.MiuixTheme
import top.yukonga.miuix.kmp.theme.ThemeController

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        SsalCliBridge.ensureStarted(this)
        enableEdgeToEdge()
        setContent {
            var themeConfig by remember { mutableStateOf(ThemePreferences.load(this)) }
            val systemDark = isSystemInDarkTheme()
            val isDark = when (themeConfig.appearance) {
                ThemeAppearance.SYSTEM -> systemDark
                ThemeAppearance.LIGHT -> false
                ThemeAppearance.DARK -> true
            }
            LaunchedEffect(isDark) {
                enableEdgeToEdge(
                    statusBarStyle = SystemBarStyle.auto(
                        Color.TRANSPARENT,
                        Color.TRANSPARENT,
                    ) { isDark },
                    navigationBarStyle = SystemBarStyle.auto(
                        Color.TRANSPARENT,
                        Color.TRANSPARENT,
                    ) { isDark },
                )
            }
            val controller = remember(themeConfig) {
                ThemeController(colorSchemeMode = themeConfig.toColorSchemeMode())
            }
            val navigationEventDispatcherOwner = rememberNavigationEventDispatcherOwner(parent = null)
            CompositionLocalProvider(
                LocalNavigationEventDispatcherOwner provides navigationEventDispatcherOwner,
            ) {
                MiuixTheme(controller = controller) {
                    SsalManagerApp(
                        themeConfig = themeConfig,
                        onThemeConfigChange = { updated ->
                            themeConfig = updated
                            ThemePreferences.save(this, updated)
                        },
                        onOpenSurface = {
                            startActivity(Intent(this, SurfaceActivity::class.java))
                        },
                    )
                }
            }
        }
    }
}

@Composable
private fun SsalManagerApp(
    themeConfig: AppThemeConfig,
    onThemeConfigChange: (AppThemeConfig) -> Unit,
    onOpenSurface: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var selectedDestination by rememberSaveable { mutableStateOf(ManagerDestination.HOME) }
    var detailRoute by remember { mutableStateOf<DetailRoute>(DetailRoute.None) }
    var session by remember { mutableStateOf(GuestSession.current(context)) }
    val serviceState by GuestSessionService.state.collectAsState()
    val relayConnected by SsalCliBridge.connected.collectAsState()

    var status by remember { mutableStateOf<SsalStatus?>(null) }
    var statusLoading by remember { mutableStateOf(false) }
    var statusError by remember { mutableStateOf<String?>(null) }

    var showCreateDialog by remember { mutableStateOf(false) }
    var creatingProfile by remember { mutableStateOf(false) }
    var createError by remember { mutableStateOf<String?>(null) }

    var showPermissionDialog by rememberSaveable {
        mutableStateOf(
            missingStartupPermissions(context).isNotEmpty() &&
                !InitialPermissionPreferences.hasPrompted(context),
        )
    }
    val permissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestMultiplePermissions(),
    ) { }

    var moduleCheckDone by rememberSaveable { mutableStateOf(false) }
    var moduleIssue by remember { mutableStateOf<ModuleCheckIssue?>(null) }
    var exportingModule by remember { mutableStateOf(false) }
    var moduleExportStatus by remember { mutableStateOf<String?>(null) }
    var moduleExportError by remember { mutableStateOf(false) }
    val exportModuleLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.CreateDocument("application/zip"),
    ) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch {
            exportingModule = true
            moduleExportStatus = null
            moduleExportError = false
            val result = withContext(Dispatchers.IO) {
                exportSsalModuleZip(context, uri)
            }
            exportingModule = false
            result.fold(
                onSuccess = {
                    moduleExportStatus = context.getString(R.string.settings_export_module_done)
                    moduleExportError = false
                },
                onFailure = { err ->
                    moduleExportStatus = context.getString(
                        R.string.settings_export_module_failed,
                        err.message ?: err.javaClass.simpleName,
                    )
                    moduleExportError = true
                },
            )
        }
    }

    LaunchedEffect(showPermissionDialog, relayConnected, moduleCheckDone) {
        if (showPermissionDialog || moduleCheckDone) return@LaunchedEffect
        if (!relayConnected) {
            kotlinx.coroutines.delay(2_500L)
            if (!relayConnected) {
                moduleIssue = ModuleCheckIssue.NotInstalled
                moduleCheckDone = true
            }
            return@LaunchedEffect
        }
        val expectedVersion = runCatching {
            context.packageManager.getPackageInfo(context.packageName, 0).versionName
        }.getOrNull()?.trim()?.takeIf { it.isNotEmpty() }
        val installedRaw = withContext(Dispatchers.IO) { SsalCliBridge.queryVersion() }
        val installedVersion = parseSsalVersionNumber(installedRaw)
        moduleIssue = when {
            installedVersion == null -> ModuleCheckIssue.NotInstalled
            expectedVersion != null && installedVersion != expectedVersion -> {
                ModuleCheckIssue.VersionMismatch(installedVersion, expectedVersion)
            }
            else -> null
        }
        moduleCheckDone = true
    }

    fun refreshStatus() {
        if (!relayConnected || statusLoading) return
        scope.launch {
            statusLoading = true
            val result = withContext(Dispatchers.IO) { SsalCliBridge.queryStatus() }
            statusLoading = false
            result.onSuccess {
                status = it
                statusError = null
            }.onFailure {
                statusError = it.message
            }
        }
    }

    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        SsalCliBridge.ensureStarted(context)
        session = GuestSession.current(context)
        if (relayConnected) refreshStatus()
    }

    LaunchedEffect(relayConnected, serviceState.phase) {
        session = GuestSession.current(context)
        if (relayConnected) {
            refreshStatus()
        }
    }

    LaunchedEffect(relayConnected, status?.lastJob?.id, status?.lastJob?.status) {
        val job = status?.lastJob
        if (relayConnected && job?.operation == "add" && job.status == "running") {
            while (true) {
                kotlinx.coroutines.delay(1_000L)
                refreshStatus()
            }
        }
    }

    val disabledDestinations = if (relayConnected) {
        emptySet()
    } else {
        setOf(
            ManagerDestination.PROFILES,
            ManagerDestination.APPS,
            ManagerDestination.IMAGES,
            ManagerDestination.STORAGE,
            ManagerDestination.DIAGNOSTICS,
        )
    }

    LaunchedEffect(disabledDestinations, selectedDestination) {
        if (selectedDestination in disabledDestinations) {
            selectedDestination = ManagerDestination.HOME
            detailRoute = DetailRoute.None
        }
    }

    AdaptiveManagerShell(
        selected = selectedDestination,
        disabledDestinations = disabledDestinations,
        hasDetail = detailRoute != DetailRoute.None,
        onSelectDestination = { dest ->
            if (dest !in disabledDestinations) {
                selectedDestination = dest
                detailRoute = DetailRoute.None
            }
        },
        onBackFromDetail = { detailRoute = DetailRoute.None },
    ) { _, openDrawer ->
        when (val detail = detailRoute) {
            is DetailRoute.ProfileDetail -> ProfileDetailScreen(
                profileName = detail.profileName,
                relayConnected = relayConnected,
                status = status,
                serviceState = serviceState,
                session = session,
                onBack = { detailRoute = DetailRoute.None },
                onRefreshStatus = ::refreshStatus,
                onStartProfile = { GuestSessionService.startProfile(context, it) },
                onOpenSurface = onOpenSurface,
                onOpenApps = {
                    selectedDestination = ManagerDestination.APPS
                    detailRoute = DetailRoute.None
                },
                onStopGuest = { GuestSessionService.stopGuest(context) },
            )
            is DetailRoute.ImageDetail -> ImageDetailScreen(
                image = detail.image,
                relayConnected = relayConnected,
                onBack = { detailRoute = DetailRoute.None },
                onRefreshStatus = ::refreshStatus,
            )
            DetailRoute.AddImage -> AddImageScreen(
                relayConnected = relayConnected,
                status = status,
                onBack = { detailRoute = DetailRoute.None },
                onRefresh = ::refreshStatus,
            )
            DetailRoute.None -> when (selectedDestination) {
                ManagerDestination.HOME -> HomeScreen(
                    openDrawer = openDrawer,
                    relayConnected = relayConnected,
                    status = status,
                    statusError = statusError,
                    serviceState = serviceState,
                    session = session,
                    onRefresh = ::refreshStatus,
                    onOpenSurface = onOpenSurface,
                    onStartProfile = { GuestSessionService.startProfile(context, it) },
                    onStopGuest = { GuestSessionService.stopGuest(context) },
                    onOpenProfileDetail = { detailRoute = DetailRoute.ProfileDetail(it) },
                    onOpenCreateProfile = {
                        createError = null
                        showCreateDialog = true
                    },
                    onOpenImages = {
                        if (relayConnected) selectedDestination = ManagerDestination.IMAGES
                    },
                    onOpenDiagnostics = {
                        if (relayConnected) selectedDestination = ManagerDestination.DIAGNOSTICS
                    },
                )
                ManagerDestination.PROFILES -> ProfilesScreen(
                    openDrawer = openDrawer,
                    relayConnected = relayConnected,
                    status = status,
                    statusError = statusError,
                    serviceState = serviceState,
                    session = session,
                    onRefresh = ::refreshStatus,
                    onOpenDetail = { detailRoute = DetailRoute.ProfileDetail(it) },
                    onStartProfile = { GuestSessionService.startProfile(context, it) },
                    onOpenSurface = onOpenSurface,
                    onStopGuest = { GuestSessionService.stopGuest(context) },
                    onOpenCreateProfile = {
                        createError = null
                        showCreateDialog = true
                    },
                )
                ManagerDestination.APPS -> AppsScreen(
                    openDrawer = openDrawer,
                    status = status,
                    serviceState = serviceState,
                    session = session,
                    onOpenSurface = onOpenSurface,
                    onOpenProfiles = {
                        selectedDestination = ManagerDestination.PROFILES
                        detailRoute = DetailRoute.None
                    },
                )
                ManagerDestination.IMAGES -> ImagesScreen(
                    openDrawer = openDrawer,
                    relayConnected = relayConnected,
                    status = status,
                    onRefresh = ::refreshStatus,
                    onOpenImageDetail = { detailRoute = DetailRoute.ImageDetail(it) },
                    onOpenAddImage = { detailRoute = DetailRoute.AddImage },
                )
                ManagerDestination.STORAGE -> StorageScreen(
                    openDrawer = openDrawer,
                    status = status,
                )
                ManagerDestination.DIAGNOSTICS -> DiagnosticsScreen(
                    openDrawer = openDrawer,
                    relayConnected = relayConnected,
                )
                ManagerDestination.SETTINGS -> SettingsScreen(
                    openDrawer = openDrawer,
                    relayConnected = relayConnected,
                    themeConfig = themeConfig,
                    onThemeConfigChange = onThemeConfigChange,
                )
                ManagerDestination.ABOUT -> AboutScreen(
                    openDrawer = openDrawer,
                )
            }
        }
    }

    if (showCreateDialog) {
        CreateProfileDialog(
            images = status?.images.orEmpty(),
            creating = creatingProfile,
            error = createError,
            onDismiss = {
                if (!creatingProfile) showCreateDialog = false
            },
            onCreate = { imageName, profileName ->
                scope.launch {
                    creatingProfile = true
                    createError = null
                    val result = withContext(Dispatchers.IO) {
                        SsalCliBridge.createProfile(imageName, profileName)
                    }
                    creatingProfile = false
                    if (result.ok) {
                        showCreateDialog = false
                        refreshStatus()
                    } else {
                        createError = result.summary
                    }
                }
            },
        )
    }

    if (showPermissionDialog) {
        InitialPermissionDialog(
            onDismiss = {
                InitialPermissionPreferences.markPrompted(context)
                showPermissionDialog = false
            },
            onConfirm = {
                InitialPermissionPreferences.markPrompted(context)
                showPermissionDialog = false
                val missing = missingStartupPermissions(context)
                if (missing.isNotEmpty()) {
                    permissionLauncher.launch(missing.toTypedArray())
                }
            },
        )
    }

    moduleIssue?.let { issue ->
        ModuleInstallDialog(
            issue = issue,
            exporting = exportingModule,
            exportStatus = moduleExportStatus,
            exportError = moduleExportError,
            onDismiss = {
                moduleIssue = null
                moduleCheckDone = true
            },
            onExportZip = { exportModuleLauncher.launch("ssal-module.zip") },
        )
    }
}
