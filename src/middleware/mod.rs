pub mod logger;

pub use self::logger::LogLayer;
use crate::service::Service;
use std::sync::Arc;

pub trait Layer<S> {
    type Service;

    fn layer(&self, inner: S) -> Self::Service;
}

#[derive(Clone)]
pub struct Stack<L, S> {
    layer: L,
    service: S,
}

impl<L, S> Stack<L, S> {
    pub fn new(layer: L, service: S) -> Self {
        Self { layer, service }
    }
}

impl<L, S, Req> Service<Req> for Stack<L, S>
where
    L: Layer<S>,
    S: Clone,
    L::Service: Service<Req>,
{
    type Response = <L::Service as Service<Req>>::Response;
    type Error = <L::Service as Service<Req>>::Error;
    type Future = <L::Service as Service<Req>>::Future;

    fn call(&self, req: Req) -> Self::Future {
        let s = self.layer.layer(self.service.clone());
        s.call(req)
    }
}

#[derive(Clone)]
pub struct ArcLayer<S>(Arc<S>);

impl<S> ArcLayer<S> {
    pub fn new(service: S) -> Self {
        Self(Arc::new(service))
    }
}

impl<S> Layer<S> for ArcLayer<S>
where
    S: Service<crate::Request>,
{
    type Service = Arc<S>;

    fn layer(&self, _inner: S) -> Self::Service {
        self.0.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    // Mock service for testing
    #[derive(Clone)]
    struct MockService {
        value: i32,
    }

    impl MockService {
        fn new(value: i32) -> Self {
            Self { value }
        }
    }

    // Simple future that returns immediately
    struct ReadyFuture<T>(Option<T>);

    impl<T: Unpin> Future for ReadyFuture<T> {
        type Output = T;

        fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
            Poll::Ready(self.0.take().unwrap())
        }
    }

    impl Service<i32> for MockService {
        type Response = i32;
        type Error = ();
        type Future = ReadyFuture<Result<i32, ()>>;

        fn call(&self, req: i32) -> Self::Future {
            ReadyFuture(Some(Ok(self.value + req)))
        }
    }

    // Mock layer for testing
    #[derive(Clone)]
    struct MockLayer {
        multiplier: i32,
    }

    impl MockLayer {
        fn new(multiplier: i32) -> Self {
            Self { multiplier }
        }
    }

    #[derive(Clone)]
    struct MockLayeredService<S> {
        inner: S,
        multiplier: i32,
    }

    impl<S: Service<i32, Response = i32, Error = ()>> Service<i32> for MockLayeredService<S>
    where
        S::Future: Unpin,
    {
        type Response = i32;
        type Error = ();
        type Future = ReadyFuture<Result<i32, ()>>;

        fn call(&self, req: i32) -> Self::Future {
            ReadyFuture(Some(Ok(req * self.multiplier)))
        }
    }

    impl<S> Layer<S> for MockLayer {
        type Service = MockLayeredService<S>;

        fn layer(&self, inner: S) -> Self::Service {
            MockLayeredService {
                inner,
                multiplier: self.multiplier,
            }
        }
    }

    // Identity layer for testing
    #[derive(Clone)]
    struct IdentityLayer;

    impl<S> Layer<S> for IdentityLayer {
        type Service = S;

        fn layer(&self, inner: S) -> Self::Service {
            inner
        }
    }

    #[test]
    fn testStackNewCreatesInstance() {
        let layer = MockLayer::new(2);
        let service = MockService::new(10);
        let stack = Stack::new(layer.clone(), service.clone());

        assert_eq!(stack.layer.multiplier, 2);
        assert_eq!(stack.service.value, 10);
    }

    #[test]
    fn testStackClonePreservesValues() {
        let layer = MockLayer::new(3);
        let service = MockService::new(5);
        let stack = Stack::new(layer, service);
        let cloned = stack.clone();

        assert_eq!(cloned.layer.multiplier, 3);
        assert_eq!(cloned.service.value, 5);
    }

    #[test]
    fn testStackCallDelegatesCorrectly() {
        let layer = MockLayer::new(2);
        let service = MockService::new(10);
        let stack = Stack::new(layer, service);

        // The mock layer multiplies input by multiplier (2)
        let future = stack.call(5);
        let result = futures_lite::future::block_on(async {
            let mut fut = future;
            std::pin::Pin::new(&mut fut).await
        });

        assert_eq!(result, Ok(10)); // 5 * 2 = 10
    }

    #[test]
    fn testStackWithIdentityLayerPassesThrough() {
        let layer = IdentityLayer;
        let service = MockService::new(100);
        let stack = Stack::new(layer, service);

        let future = stack.call(5);
        let result = futures_lite::future::block_on(async {
            let mut fut = future;
            std::pin::Pin::new(&mut fut).await
        });

        // Identity layer passes through, MockService adds value (100) + req (5)
        assert_eq!(result, Ok(105));
    }

    #[test]
    fn testArcLayerNewWrapsInArc() {
        let service = MockService::new(42);
        let arc_layer = ArcLayer::new(service);

        assert_eq!(Arc::strong_count(&arc_layer.0), 1);
    }

    #[test]
    fn testArcLayerCloneSharesArc() {
        let service = MockService::new(42);
        let arc_layer = ArcLayer::new(service);
        let cloned = arc_layer.clone();

        assert_eq!(Arc::strong_count(&arc_layer.0), 2);
        assert_eq!(Arc::strong_count(&cloned.0), 2);
    }

    #[test]
    fn testArcLayerLayerReturnsClonedArc() {
        let service = MockService::new(42);
        let arc_layer = ArcLayer::new(service);
        let dummy_service = MockService::new(999);

        // ArcLayer ignores inner and returns its own Arc
        let result = arc_layer.layer(dummy_service);

        assert_eq!(Arc::strong_count(&result), 2); // arc_layer.0 + result
        assert_eq!(result.value, 42); // Should be original service, not dummy
    }

    #[test]
    fn testArcLayerMultipleLayerCallsShareSameArc() {
        let service = MockService::new(42);
        let arc_layer = ArcLayer::new(service);
        let dummy1 = MockService::new(1);
        let dummy2 = MockService::new(2);

        let result1 = arc_layer.layer(dummy1);
        let result2 = arc_layer.layer(dummy2);

        // All should point to the same Arc
        assert_eq!(Arc::strong_count(&arc_layer.0), 3);
        assert!(Arc::ptr_eq(&result1, &result2));
    }
}
