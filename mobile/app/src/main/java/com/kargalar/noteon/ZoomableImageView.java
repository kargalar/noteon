package com.kargalar.noteon;

import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Matrix;
import android.graphics.drawable.AnimatedImageDrawable;
import android.graphics.drawable.Drawable;
import android.os.Build;
import android.view.GestureDetector;
import android.view.MotionEvent;
import android.view.ScaleGestureDetector;
import android.view.VelocityTracker;
import android.view.ViewConfiguration;
import android.view.animation.DecelerateInterpolator;
import android.widget.ImageView;
import android.widget.OverScroller;

public final class ZoomableImageView extends ImageView {
    public interface Listener {
        void onSingleTap();
        void onDismissDrag(float dy, float progress);
        void onDismissRelease(float dy, float velocityY);
        boolean canSwipeHorizontal();
        void onHorizontalDrag(float dx);
        void onHorizontalRelease(float dx, float velocityX);
    }

    private static final float MIN_ZOOM = 1.0f;
    private static final float DOUBLE_TAP_ZOOM = 2.5f;
    private static final float MAX_ZOOM = 6.0f;

    private final Matrix drawMatrix = new Matrix();
    private final float[] matrixValues = new float[9];
    private final ScaleGestureDetector scaleDetector;
    private final GestureDetector gestureDetector;
    private final OverScroller scroller;
    private final float touchSlop;

    private Listener listener;
    private ValueAnimator activeAnimator;
    private VelocityTracker velocityTracker;

    private float baseScale = 1.0f;
    private float currentZoom = 1.0f;
    private float panX;
    private float panY;

    private static final int DRAG_NONE = 0;
    private static final int DRAG_VERTICAL = 1;
    private static final int DRAG_HORIZONTAL = 2;
    private int dragMode = DRAG_NONE;
    private float downX;
    private float downY;
    private float lastDragDeltaX;
    private float lastDragDeltaY;
    private boolean multiTouchSeen;

    public ZoomableImageView(Context context) {
        super(context);
        setScaleType(ScaleType.MATRIX);
        scroller = new OverScroller(context);
        touchSlop = ViewConfiguration.get(context).getScaledTouchSlop();

        scaleDetector = new ScaleGestureDetector(context, new ScaleGestureDetector.SimpleOnScaleGestureListener() {
            @Override
            public boolean onScaleBegin(ScaleGestureDetector detector) {
                cancelAnimations();
                cancelActiveDrag();
                return true;
            }

            @Override
            public boolean onScale(ScaleGestureDetector detector) {
                float factor = detector.getScaleFactor();
                if (Float.isNaN(factor) || Float.isInfinite(factor)) return false;
                float targetZoom = Math.max(0.65f, Math.min(MAX_ZOOM, currentZoom * factor));
                zoomAround(targetZoom, detector.getFocusX(), detector.getFocusY());
                return true;
            }

            @Override
            public void onScaleEnd(ScaleGestureDetector detector) {
                if (currentZoom < MIN_ZOOM) {
                    animateZoomTo(MIN_ZOOM, getWidth() * 0.5f, getHeight() * 0.5f);
                }
            }
        });

        gestureDetector = new GestureDetector(context, new GestureDetector.SimpleOnGestureListener() {
            @Override
            public boolean onDown(MotionEvent e) {
                scroller.forceFinished(true);
                return true;
            }

            @Override
            public boolean onSingleTapConfirmed(MotionEvent e) {
                if (listener != null) listener.onSingleTap();
                return true;
            }

            @Override
            public boolean onDoubleTap(MotionEvent e) {
                float target = currentZoom > 1.25f ? MIN_ZOOM : DOUBLE_TAP_ZOOM;
                animateZoomTo(target, e.getX(), e.getY());
                return true;
            }

            @Override
            public boolean onScroll(MotionEvent e1, MotionEvent e2, float distanceX, float distanceY) {
                if (scaleDetector.isInProgress() || multiTouchSeen || e2.getPointerCount() > 1) {
                    return false;
                }
                if (isZoomed()) {
                    panX -= distanceX;
                    panY -= distanceY;
                    clampPan();
                    applyMatrix();
                    return true;
                }
                return false;
            }

            @Override
            public boolean onFling(MotionEvent e1, MotionEvent e2, float velocityX, float velocityY) {
                if (!isZoomed() || scaleDetector.isInProgress()) return false;
                Drawable drawable = getDrawable();
                if (drawable == null) return false;
                float contentW = drawable.getIntrinsicWidth() * baseScale * currentZoom;
                float contentH = drawable.getIntrinsicHeight() * baseScale * currentZoom;
                int maxPanX = Math.max(0, Math.round((contentW - getWidth()) * 0.5f));
                int maxPanY = Math.max(0, Math.round((contentH - getHeight()) * 0.5f));
                scroller.fling(
                    Math.round(panX),
                    Math.round(panY),
                    Math.round(velocityX),
                    Math.round(velocityY),
                    -maxPanX,
                    maxPanX,
                    -maxPanY,
                    maxPanY
                );
                postInvalidateOnAnimation();
                return true;
            }
        });
    }

    public void setListener(Listener listener) {
        this.listener = listener;
    }

    public boolean isZoomed() {
        return currentZoom > 1.02f;
    }

    public void resetZoom() {
        cancelAnimations();
        scroller.forceFinished(true);
        currentZoom = MIN_ZOOM;
        panX = 0.0f;
        panY = 0.0f;
        applyMatrix();
    }

    @Override
    public void setImageDrawable(Drawable drawable) {
        Drawable previous = getDrawable();
        if (Build.VERSION.SDK_INT >= 28 && previous instanceof AnimatedImageDrawable animated) {
            animated.stop();
        }
        super.setImageDrawable(drawable);
        currentZoom = MIN_ZOOM;
        panX = 0.0f;
        panY = 0.0f;
        recomputeBaseScale();
        applyMatrix();
    }

    @Override
    protected void onDetachedFromWindow() {
        cancelAnimations();
        Drawable current = getDrawable();
        if (Build.VERSION.SDK_INT >= 28 && current instanceof AnimatedImageDrawable animated) {
            animated.stop();
        }
        if (velocityTracker != null) {
            velocityTracker.recycle();
            velocityTracker = null;
        }
        super.onDetachedFromWindow();
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldw, int oldh) {
        super.onSizeChanged(w, h, oldw, oldh);
        recomputeBaseScale();
        clampPan();
        applyMatrix();
    }

    @Override
    public void computeScroll() {
        if (scroller.computeScrollOffset()) {
            panX = scroller.getCurrX();
            panY = scroller.getCurrY();
            clampPan();
            applyMatrix();
            postInvalidateOnAnimation();
        }
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        if (velocityTracker == null) {
            velocityTracker = VelocityTracker.obtain();
        }
        velocityTracker.addMovement(event);

        if (event.getPointerCount() > 1) {
            multiTouchSeen = true;
            cancelActiveDrag();
        }

        boolean handled = scaleDetector.onTouchEvent(event);
        handled |= gestureDetector.onTouchEvent(event);

        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN -> {
                downX = event.getX();
                downY = event.getY();
                lastDragDeltaX = 0.0f;
                lastDragDeltaY = 0.0f;
                dragMode = DRAG_NONE;
                multiTouchSeen = false;
                if (getParent() != null) {
                    getParent().requestDisallowInterceptTouchEvent(true);
                }
            }
            case MotionEvent.ACTION_MOVE -> {
                if (!scaleDetector.isInProgress() && !multiTouchSeen && !isZoomed() && listener != null) {
                    float dx = event.getX() - downX;
                    float dy = event.getY() - downY;
                    if (dragMode == DRAG_NONE) {
                        if (Math.abs(dy) > touchSlop && Math.abs(dy) > Math.abs(dx) * 1.15f) {
                            dragMode = DRAG_VERTICAL;
                        } else if (listener.canSwipeHorizontal()
                            && Math.abs(dx) > touchSlop
                            && Math.abs(dx) > Math.abs(dy) * 1.15f) {
                            dragMode = DRAG_HORIZONTAL;
                        }
                    }
                    if (dragMode == DRAG_VERTICAL) {
                        lastDragDeltaY = dy;
                        float dismissDist = Math.max(180.0f, getHeight() * 0.25f);
                        float progress = Math.min(1.0f, Math.abs(dy) / dismissDist);
                        listener.onDismissDrag(dy, progress);
                        handled = true;
                    } else if (dragMode == DRAG_HORIZONTAL) {
                        lastDragDeltaX = dx;
                        listener.onHorizontalDrag(dx);
                        handled = true;
                    }
                }
            }
            case MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                float vx = 0.0f;
                float vy = 0.0f;
                if (velocityTracker != null) {
                    velocityTracker.computeCurrentVelocity(1000);
                    vx = velocityTracker.getXVelocity();
                    vy = velocityTracker.getYVelocity();
                    velocityTracker.recycle();
                    velocityTracker = null;
                }
                if (dragMode == DRAG_VERTICAL && listener != null) {
                    listener.onDismissRelease(lastDragDeltaY, vy);
                } else if (dragMode == DRAG_HORIZONTAL && listener != null) {
                    listener.onHorizontalRelease(lastDragDeltaX, vx);
                }
                dragMode = DRAG_NONE;
                multiTouchSeen = false;
            }
        }
        return handled || super.onTouchEvent(event);
    }

    private void cancelActiveDrag() {
        if (dragMode == DRAG_VERTICAL && listener != null) {
            listener.onDismissRelease(0.0f, 0.0f);
        } else if (dragMode == DRAG_HORIZONTAL && listener != null) {
            listener.onHorizontalRelease(0.0f, 0.0f);
        }
        dragMode = DRAG_NONE;
    }

    private void cancelAnimations() {
        if (activeAnimator != null) {
            activeAnimator.cancel();
            activeAnimator = null;
        }
    }

    private void recomputeBaseScale() {
        Drawable drawable = getDrawable();
        if (drawable == null || getWidth() <= 0 || getHeight() <= 0) {
            baseScale = 1.0f;
            return;
        }
        int dw = drawable.getIntrinsicWidth();
        int dh = drawable.getIntrinsicHeight();
        if (dw <= 0 || dh <= 0) {
            baseScale = 1.0f;
            return;
        }
        baseScale = Math.min((float) getWidth() / dw, (float) getHeight() / dh);
    }

    private void zoomAround(float targetZoom, float focusX, float focusY) {
        float prevZoom = currentZoom;
        if (Math.abs(targetZoom - prevZoom) < 0.0001f) return;
        float ratio = targetZoom / prevZoom;
        float cx = getWidth() * 0.5f;
        float cy = getHeight() * 0.5f;
        panX = (focusX - cx) * (1.0f - ratio) + panX * ratio;
        panY = (focusY - cy) * (1.0f - ratio) + panY * ratio;
        currentZoom = targetZoom;
        clampPan();
        applyMatrix();
    }

    private void animateZoomTo(float targetZoom, float focusX, float focusY) {
        cancelAnimations();
        final float startZoom = currentZoom;
        final float startPanX = panX;
        final float startPanY = panY;

        float ratio = targetZoom / Math.max(0.01f, startZoom);
        float cx = getWidth() * 0.5f;
        float cy = getHeight() * 0.5f;
        final float endPanX;
        final float endPanY;
        if (targetZoom <= MIN_ZOOM + 0.01f) {
            endPanX = 0.0f;
            endPanY = 0.0f;
        } else {
            float rawX = (focusX - cx) * (1.0f - ratio) + startPanX * ratio;
            float rawY = (focusY - cy) * (1.0f - ratio) + startPanY * ratio;
            float[] clamped = clampPanFor(targetZoom, rawX, rawY);
            endPanX = clamped[0];
            endPanY = clamped[1];
        }

        activeAnimator = ValueAnimator.ofFloat(0.0f, 1.0f);
        activeAnimator.setDuration(220);
        activeAnimator.setInterpolator(new DecelerateInterpolator());
        activeAnimator.addUpdateListener(anim -> {
            float t = (float) anim.getAnimatedValue();
            currentZoom = startZoom + (targetZoom - startZoom) * t;
            panX = startPanX + (endPanX - startPanX) * t;
            panY = startPanY + (endPanY - startPanY) * t;
            applyMatrix();
        });
        activeAnimator.start();
    }

    private void clampPan() {
        float[] clamped = clampPanFor(currentZoom, panX, panY);
        panX = clamped[0];
        panY = clamped[1];
    }

    private float[] clampPanFor(float zoom, float tx, float ty) {
        Drawable drawable = getDrawable();
        if (drawable == null || getWidth() <= 0 || getHeight() <= 0 || zoom <= MIN_ZOOM) {
            return new float[]{0.0f, 0.0f};
        }
        float contentW = drawable.getIntrinsicWidth() * baseScale * zoom;
        float contentH = drawable.getIntrinsicHeight() * baseScale * zoom;
        float maxPanX = Math.max(0.0f, (contentW - getWidth()) * 0.5f);
        float maxPanY = Math.max(0.0f, (contentH - getHeight()) * 0.5f);
        return new float[]{
            Math.max(-maxPanX, Math.min(maxPanX, tx)),
            Math.max(-maxPanY, Math.min(maxPanY, ty))
        };
    }

    private void applyMatrix() {
        Drawable drawable = getDrawable();
        if (drawable == null || getWidth() <= 0 || getHeight() <= 0) {
            drawMatrix.reset();
            setImageMatrix(drawMatrix);
            return;
        }
        int dw = drawable.getIntrinsicWidth();
        int dh = drawable.getIntrinsicHeight();
        if (dw <= 0 || dh <= 0) {
            drawMatrix.reset();
            setImageMatrix(drawMatrix);
            return;
        }
        float totalScale = baseScale * currentZoom;
        float dx = (getWidth() - dw * totalScale) * 0.5f + panX;
        float dy = (getHeight() - dh * totalScale) * 0.5f + panY;
        drawMatrix.reset();
        drawMatrix.postScale(totalScale, totalScale);
        drawMatrix.postTranslate(dx, dy);
        setImageMatrix(drawMatrix);
        drawMatrix.getValues(matrixValues);
    }
}
